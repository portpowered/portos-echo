//! Private TOML and credentials for the prebuilt voice journeys.
use super::{CodexConfig, Path, binary};

#[cfg(feature = "codex-embed")]
pub(in crate::pinned_media) fn configure(root: &Path, port: u16) -> CodexConfig {
    write_config(root, port, "launch = 'embedded'\n")
}

#[cfg(not(feature = "codex-embed"))]
pub(in crate::pinned_media) use configure_stdio as configure;

pub(in crate::pinned_media) fn configure_stdio(root: &Path, port: u16) -> CodexConfig {
    let pin = binary();
    let mut config = write_config(root, port, &format!("binary = '{}'\n", pin.display()));
    config.binary = Some(pin);
    config
}

fn write_config(root: &Path, port: u16, launch: &str) -> CodexConfig {
    let home = root.join("home");
    std::fs::write(root.join("key"), "dummy-local-only\n").unwrap();
    std::fs::write(root.join("screen-token"), "synthetic-screen-pair").unwrap();
    // Reply/control fixtures retain their baseline; wake tests own chime proof.
    let template = include_str!("../../../../../examples/bridge.example.toml")
        .replace("wake_earcon = true", "wake_earcon = false");
    let start = template.find("[[mcp.server]]").unwrap();
    let end = start + template[start..].find("[screen]").unwrap();
    let text = format!("{}[mcp]\nserver = []\n\n{}", &template[..start], &template[end..])
        .replace("echo.example.invalid", "127.0.0.1")
        .replace("wyoming_port = 16700", &format!("wyoming_port = {port}"))
        .replace("mode = \"chatgpt\"", "mode = \"api_key\"")
        .replace("credentials/live.json", "key")
        .replace("voice = \"default\"\n", "")
        .replace("0.0.0.0:16900", "127.0.0.1:0") // lint-rules: allow-literal replace inert example listener with loopback
        .replace("credentials/screen-pairing.txt", "screen-token")
        // Keep each persistent duplex run's post-reply listen short.
        .replace("session_listen_seconds = 15", "session_listen_seconds = 3");
    std::fs::write(
        root.join("bridge.toml"),
        format!("{text}\n[codex]\nhome = '{}'\n{launch}", home.display()),
    )
    .unwrap();
    CodexConfig {
        home: Some(home),
        ..CodexConfig::default()
    }
}
