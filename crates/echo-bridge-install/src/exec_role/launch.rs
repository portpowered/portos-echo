//! Root-side preparation of the exec role, before the launcher drops to the
//! `shell` uid (ADR 0049). Everything is opened relative to directory handles
//! without following links, since the core owns the directories involved.
use echo_boot::layout;
use rustix::{
    fs::{AtFlags, Mode, OFlags, chownat, fchmod, fchown, fstat, mkdirat, openat, renameat, statat, unlinkat},
    io::Errno,
    process::{Gid, Uid},
};
use sha2::{Digest as _, Sha256};
use std::{
    fs::File,
    io::{Read as _, Write as _},
    os::fd::OwnedFd,
    path::Path,
};

pub(crate) const TOKEN: &str = "exec-token.txt";
const TOKEN_TMP: &str = ".exec-token.txt.tmp";
type Result<T> = std::result::Result<T, &'static str>;

/// The uid and gid that own the core's files, and the exec role's own.
#[derive(Clone, Copy)]
pub(crate) struct Owners {
    pub(crate) core: (u32, u32),
    pub(crate) exec: (u32, u32),
}

/// The installed owners: the core is `nobody`, the exec role Android's `shell`.
pub(crate) const INSTALLED: Owners = Owners {
    core: (9999, 9999),
    exec: (2000, 2000),
};

/// Check the installed `[codex.exec]`, make sure the token exists, and open the
/// home to the exec uid's workspace. Returns the `echo-bridge` arguments.
pub(crate) fn prepare(root: &Path, owners: Owners) -> Result<Vec<String>> {
    let private = root.join(layout::PRIVATE);
    let text = std::fs::read_to_string(private.join(layout::CONFIG)).map_err(|_| "read exec configuration")?;
    let config = echo_config::BridgeConfig::from_toml_str(&text).map_err(|_| "invalid exec configuration")?;
    let exec = config.codex.exec.ok_or("exec role not configured")?;
    let workspace = root.join(layout::HOME).join("workspace");
    if exec.token_file != private.join(TOKEN) || exec.workspace != workspace {
        return Err("exec paths differ from the installed layout");
    }
    let digest = token_digest(&directory(&private)?, owners.core)?;
    let home = directory(&root.join(layout::HOME))?;
    open_workspace(&home, owners)?;
    copy_notes(&home, owners);
    let workspace = workspace.to_str().ok_or("invalid workspace path")?;
    Ok([
        "exec",
        "--listen",
        &exec.listen.to_string(),
        "--token-sha256",
        &digest,
        "--workspace",
        workspace,
    ]
    .map(str::to_owned)
    .to_vec())
}

/// Copy `home/notes` into the exec workspace from `install --update` (B6). The
/// notes tools retired, and the boot supervisor still runs the previous
/// release, whose launcher would copy only at its next start. Nothing to do
/// without notes; `home/notes` stays in place.
#[cfg(any(target_os = "android", all(test, target_os = "linux")))]
pub(crate) fn adopt_notes(root: &Path, owners: Owners) -> Result<()> {
    let home = directory(&root.join(layout::HOME))?;
    match statat(&home, "notes", AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => (),
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err("inspect home notes"),
    }
    open_workspace(&home, owners)?;
    copy_notes(&home, owners);
    Ok(())
}

/// A failed copy is reported and retried at the next launch; it never keeps
/// the tools off.
fn copy_notes(home: &OwnedFd, owners: Owners) {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let outcome = openat(home, "workspace", flags, Mode::empty())
        .map_err(|_| "open workspace")
        .and_then(|workspace| super::notes::migrate(home, &workspace, owners));
    let line = match outcome {
        Ok(None) => return,
        Ok(Some(copied)) => format!(
            "notes copied to the workspace: files={} bytes={} skipped={}",
            copied.files, copied.bytes, copied.skipped
        ),
        Err(error) => format!("notes copy failed: {error}"),
    };
    let _ = writeln!(std::io::stderr(), "echo-bridge exec: {line}");
}

fn directory(path: &Path) -> Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty()).map_err(|_| "open exec directory")
}

/// The core reads the token; the exec role gets only its SHA-256.
fn token_digest(private: &OwnedFd, core: (u32, u32)) -> Result<String> {
    let read = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let token = match openat(private, TOKEN, read, Mode::empty()) {
        Ok(fd) => {
            let mut token = String::new();
            File::from(fd)
                .take(65)
                .read_to_string(&mut token)
                .map_err(|_| "read exec token")?;
            token
        }
        Err(Errno::NOENT) => create_token(private, core)?,
        Err(_) => return Err("open exec token"),
    };
    let token = token.trim();
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid exec token");
    }
    Ok(hex::encode(Sha256::digest(token.as_bytes())))
}

fn create_token(private: &OwnedFd, core: (u32, u32)) -> Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")
        .and_then(|mut entropy| entropy.read_exact(&mut bytes))
        .map_err(|_| "generate exec token")?;
    let token = hex::encode(bytes);
    match unlinkat(private, TOKEN_TMP, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => (),
        Err(_) => return Err("clear exec token draft"),
    }
    let create = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = openat(private, TOKEN_TMP, create, Mode::from_raw_mode(0o600)).map_err(|_| "create exec token")?;
    fchown(&fd, Some(Uid::from_raw(core.0)), Some(Gid::from_raw(core.1))).map_err(|_| "own exec token")?;
    fchmod(&fd, Mode::from_raw_mode(0o600)).map_err(|_| "protect exec token")?;
    let mut file = File::from(fd);
    file.write_all(token.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| "write exec token")?;
    renameat(private, TOKEN_TMP, private, TOKEN).map_err(|_| "publish exec token")?;
    Ok(token)
}

/// The home stays the core's; group traverse (0710) lets the exec uid, a member
/// of the core's group, reach only the workspace it owns inside.
fn open_workspace(home: &OwnedFd, owners: Owners) -> Result<()> {
    let meta = fstat(home).map_err(|_| "inspect home")?;
    if (meta.st_uid, meta.st_gid) != owners.core || !matches!(meta.st_mode & 0o7777, 0o700 | 0o710) {
        return Err("unsafe home directory");
    }
    fchmod(home, Mode::from_raw_mode(0o710)).map_err(|_| "open home to the exec role")?;
    match mkdirat(home, "workspace", Mode::from_raw_mode(0o700)) {
        Ok(()) => chownat(
            home,
            "workspace",
            Some(Uid::from_raw(owners.exec.0)),
            Some(Gid::from_raw(owners.exec.1)),
            AtFlags::SYMLINK_NOFOLLOW,
        )
        .map_err(|_| "own workspace")?,
        Err(Errno::EXIST) => (),
        Err(_) => return Err("create workspace"),
    }
    let meta = statat(home, "workspace", AtFlags::SYMLINK_NOFOLLOW).map_err(|_| "inspect workspace")?;
    let directory = rustix::fs::FileType::from_raw_mode(meta.st_mode) == rustix::fs::FileType::Directory;
    if !directory || (meta.st_uid, meta.st_gid) != owners.exec || meta.st_mode & 0o7777 != 0o700 {
        return Err("unsafe workspace directory");
    }
    Ok(())
}
