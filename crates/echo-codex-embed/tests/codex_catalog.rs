//! T3 tool-catalog measurement (docs/design/tool-catalog-spike.md) against the embedded app server.
#![cfg(all(target_os = "linux", feature = "embedded"))]

#[path = "support/codex_relay.rs"]
mod relay;
use std::{error::Error, path::Path, process::Command};

#[test]
fn t3_session_tool_catalog() -> Result<(), Box<dyn Error>> {
    // The replay starts this test again as its app server: one embedded generation on stdio.
    if let Ok(config) = std::env::var("ECHO_CODEX_RELAY") {
        return relay::run(&config);
    }
    let replay =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../echo-lab/src/lab_run/sim/session/catalog_measurement/replay.py");
    let status = Command::new("python3")
        .arg("-B")
        .arg(replay)
        .arg("replay")
        .arg(std::env::current_exe()?)
        .status()?;
    assert!(status.success(), "catalog replay failed");
    Ok(())
}
