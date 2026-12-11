#![cfg(test)]
//! T3: prebuilt binary, pinned hassmic-host and the Codex voice owner on IPv4 loopback.
use serde_json::{Value, json};
use std::io::Write;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines},
    process::Command,
};
#[cfg(target_os = "linux")]
#[path = "device_support/a1_socket/mod.rs"]
mod a1_socket;
#[path = "bridge_observer/bridge_barge.rs"]
mod bridge_barge;
#[path = "bridge_observer/bridge_barge_mic.rs"]
mod bridge_barge_mic;
#[path = "bridge_observer/bridge_reply_start.rs"]
mod bridge_reply_start;
#[path = "bridge_support/bridge_short.rs"]
mod bridge_short;
#[path = "bridge_support/bridge_wire_auth.rs"]
mod bridge_wire_auth;
#[path = "bridge_support/bridge_wire_auth_failure.rs"]
mod bridge_wire_auth_failure;
#[path = "bridge_support/bridge_wire_screen.rs"]
mod bridge_wire_screen;
#[path = "caption_e2e/mod.rs"]
mod caption_e2e;
#[path = "device_support/hassmic_name.rs"]
mod hassmic_name;
#[path = "device_support/staged_bridge.rs"]
mod staged_bridge;
// Observation ceiling for slow instrumented loopback runs; product deadlines stay unchanged.
const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);
/// Gap between re-reads of a trace file or health endpoint while waiting for the bridge.  A bare `yield_now` loop
/// re-read the whole file thousands of times a second and starved the coverage-instrumented bridge it was waiting on.
const POLL_INTERVAL: Duration = Duration::from_millis(5);

#[path = "codex_operator/mod.rs"]
mod codex_operator;
#[path = "bridge_observer/process.rs"]
mod process;
use process::Process;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn host() -> Command {
    let mut command = Command::new("sh");
    command
        .arg("crates/echo-bridge/tests/bridge_observer/host.sh")
        .current_dir(root());
    command
}
fn trace(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
async fn health(address: &str, method: &str, path: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream
        .write_all(format!("{method} {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    response
}

#[tokio::test]
async fn t3_agent_home_removed_inline_keys_name_replacement_before_effects() {
    let root = tempfile::tempdir().unwrap();
    for (key, kind) in [("instructions", "runner"), ("live_instructions", "voice")] {
        let config = root.path().join("bridge.toml");
        let trace = root.path().join("trace");
        let input = include_str!("../../../examples/bridge.example.toml").replace("echo.example.invalid", "127.0.0.1");
        std::fs::write(&config, format!("{input}\n[codex]\n{key}='discarded prompt'\n")).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_echo-bridge"))
            .args(["--config", config.to_str().unwrap(), "--trace", trace.to_str().unwrap()])
            .output()
            .await
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(output.stdout, b"");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            format!("echo-bridge: codex.{key}: removed; use <home>/prompts/{kind}.md\n")
        );
        assert!(!trace.exists());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
