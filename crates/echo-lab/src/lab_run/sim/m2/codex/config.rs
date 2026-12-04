use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::process::Command;

/// A private external fixture owner, never a repository credential directory.
pub(in crate::lab_run::sim) struct Root(pub PathBuf);
impl Root {
    pub fn new() -> Result<Self, String> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir()
            .canonicalize()
            .map_err(|_| "m2: private parent unavailable")?
            .join(format!(
                "echo-m2-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        Self::create(path)
    }

    pub(in crate::lab_run::sim) fn create(path: PathBuf) -> Result<Self, String> {
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder.create(&path).map_err(|_| "m2: cannot create private root")?;
        }
        let root = Self(path);
        Ok(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(super) fn configure(
    command: &mut Command,
    root: &Path,
    port: u16,
    origin: &str,
    trace: &Path,
    ca_file: Option<&Path>,
) -> Result<(), String> {
    let template = include_str!("../../../../../../../examples/bridge.example.toml");
    let start = template
        .find("[[mcp.server]]")
        .ok_or("m2: missing example MCP section")?;
    let end = start + template[start..].find("[screen]").ok_or("m2: missing example screen")?;
    let text = format!("{}[mcp]\nserver = []\n\n{}", &template[..start], &template[end..])
        .replace("echo.example.invalid", "127.0.0.1")
        .replace("wyoming_port = 16700", &format!("wyoming_port = {port}"))
        .replace("mode = \"chatgpt\"", "mode = \"api_key\"")
        .replace("credentials/live.json", "key")
        .replace("voice = \"default\"\n", "")
        .replace("0.0.0.0:16900", "127.0.0.1:0") // lint-rules: allow-literal inert example listener replaced with loopback
        .replace("credentials/screen-pairing.txt", "pairing")
        // Keep each persistent duplex run's post-reply listen short.
        .replace("session_listen_seconds = 15", "session_listen_seconds = 3");
    embedded_environment(command, origin);
    let ca = ca_file.map_or_else(String::new, |path| format!("ca_file = '{}'\n", path.display()));
    for (name, contents) in [
        (
            "bridge.toml",
            format!("{text}\n[codex]\n{ca}home = '{}'\n", root.join("home").display()),
        ),
        ("key", "dummy-local-only\n".into()),
        ("pairing", "synthetic-local-screen".into()),
    ] {
        std::fs::write(root.join(name), contents).map_err(|_| "m2: cannot write private config")?;
    }
    command.current_dir(root).args([
        "--config",
        "bridge.toml",
        "--health-listen",
        "127.0.0.1:0",
        "--live-loopback",
        origin,
        "--model-loopback",
        origin,
        "--sim-clock",
        "--trace",
    ]);
    command.arg(trace);
    Ok(())
}

pub(super) fn disable_earcon(root: &Path) -> Result<(), String> {
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "m2: missing private config")?;
    std::fs::write(path, text.replace("wake_earcon = true", "wake_earcon = false"))
        .map_err(|_| "m2: cannot disable fixture earcon".into())
}

pub(in crate::lab_run::sim) fn embedded_environment(command: &mut Command, origin: &str) {
    command.env("CODEX_REFRESH_TOKEN_URL_OVERRIDE", format!("{origin}/token"));
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        command.env(key, origin);
    }
    command.env("NO_PROXY", "127.0.0.1").env("no_proxy", "127.0.0.1");
}

pub(super) fn child_count(pid: u32) -> Result<usize, String> {
    let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).map_err(|_| "m2: cannot inspect bridge tasks")?;
    let mut children = std::collections::BTreeSet::new();
    for task in tasks {
        let task = task.map_err(|_| "m2: cannot inspect bridge task")?;
        match std::fs::read_to_string(task.path().join("children")) {
            Ok(pids) => children.extend(pids.split_ascii_whitespace().map(str::to_owned)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("m2: cannot inspect bridge children".into()),
        }
    }
    Ok(children.len())
}

#[cfg(test)]
pub(super) fn add_retired_keys(root: &Path) -> Result<(), String> {
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(root.join("bridge.toml"))
        .map_err(|_| "m2: cannot open legacy config fixture")?;
    writeln!(file, "launch = 'standalone'\nbinary = 'absent-private-legacy-binary'")
        .map_err(|_| "m2: cannot add retired fixture keys".to_owned())
}
