//! `echo-bridge exec`: the exec role (B2, ADR 0049). It serves Codex's
//! exec-server to the core over loopback, so Codex's shell and file tools run
//! as this process's uid in its workspace, under its resource limits.
//!
//! On the Echo the boot launcher drops to Android's `shell` uid before this
//! runs. The uid is the boundary: `private/` and the rest of the agent home are
//! the core's and closed to it. Codex's own sandbox is off (external policy).
use rustix::{
    fs::Mode,
    process::{Resource, Rlimit, chdir, geteuid, setrlimit, umask},
};
use std::{
    ffi::OsString,
    fs,
    io::Write as _,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

pub(crate) mod launch;
mod notes;
#[cfg(all(test, target_os = "linux"))]
mod tests;

/// Per process: each tool command gets its own allowance. The server's own
/// CPU time also counts, so the boot supervisor restarts it after this much.
const CPU_SECONDS: u64 = 600;
const ADDRESS_SPACE: u64 = 2 << 30;
const PROCESSES: u64 = 512;
const FILE_SIZE: u64 = 64 << 20;
pub(crate) const TMP: &str = ".tmp";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Args {
    pub(crate) listen: SocketAddr,
    pub(crate) token_sha256: [u8; 32],
    pub(crate) workspace: PathBuf,
}

pub(crate) fn dispatch(args: impl Iterator<Item = OsString>) -> ExitCode {
    let outcome = parse(args).and_then(|args| {
        let token = args.token_sha256;
        confine(&args.workspace)?;
        serve(args.listen, token)
    });
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "echo-bridge exec: {error}");
            ExitCode::from(2)
        }
    }
}

pub(crate) fn parse(args: impl Iterator<Item = OsString>) -> Result<Args, &'static str> {
    let args = args
        .map(OsString::into_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "invalid arguments")?;
    let [listen_flag, listen, token_flag, token, workspace_flag, workspace] = args.as_slice() else {
        return Err("usage: exec --listen ADDR --token-sha256 HEX --workspace DIR");
    };
    if (listen_flag.as_str(), token_flag.as_str(), workspace_flag.as_str())
        != ("--listen", "--token-sha256", "--workspace")
    {
        return Err("usage: exec --listen ADDR --token-sha256 HEX --workspace DIR");
    }
    let listen: SocketAddr = listen.parse().map_err(|_| "invalid listen address")?;
    if !listen.ip().is_loopback() || listen.port() == 0 {
        return Err("listen address must be loopback with a nonzero port");
    }
    let mut token_sha256 = [0; 32];
    hex::decode_to_slice(token, &mut token_sha256).map_err(|_| "invalid token digest")?;
    let workspace = PathBuf::from(workspace);
    if !workspace.is_absolute() {
        return Err("workspace must be absolute");
    }
    Ok(Args {
        listen,
        token_sha256,
        workspace,
    })
}

/// Enter the workspace under the role's limits. Children inherit all of it.
pub(crate) fn confine(workspace: &Path) -> Result<(), &'static str> {
    if cfg!(target_os = "android") && geteuid().is_root() {
        return Err("refusing to serve tools as root");
    }
    let meta = fs::symlink_metadata(workspace).map_err(|_| "workspace unavailable")?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err("workspace must be a directory this uid owns, closed to others");
    }
    chdir(workspace).map_err(|_| "enter workspace")?;
    umask(Mode::from_raw_mode(0o077));
    match fs::DirBuilder::new().mode(0o700).create(TMP) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err("create workspace temporary directory"),
    }
    rustix::thread::set_no_new_privs(true).map_err(|_| "set no_new_privs")?;
    for (resource, limit) in [
        (Resource::Cpu, CPU_SECONDS),
        (Resource::As, ADDRESS_SPACE),
        (Resource::Nproc, PROCESSES),
        (Resource::Fsize, FILE_SIZE),
    ] {
        let limit = Rlimit {
            current: Some(limit),
            maximum: Some(limit),
        };
        setrlimit(resource, limit).map_err(|_| "apply resource limit")?;
    }
    Ok(())
}

fn serve(listen: SocketAddr, token_sha256: [u8; 32]) -> Result<(), &'static str> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(8)
        .enable_all()
        .build()
        .map_err(|_| "start runtime")?;
    runtime.block_on(async {
        // Writing past the file-size limit then fails with EFBIG instead of
        // killing the server; children reset the handler on exec.
        let _oversize = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::from_raw(
            rustix::process::Signal::XFSZ.as_raw(),
        ))
        .map_err(|_| "watch file-size signal")?;
        echo_codex_embed::serve(listen, token_sha256)
            .await
            .map_err(|_| "exec-server stopped")
    })
}
