use std::{path::Path, process::Command};

// The T3 replay against the embedded app server is echo-codex-embed's tests/codex_catalog.rs.

fn fixture() -> Command {
    let mut command = Command::new("python3");
    command
        .arg("-B")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lab_run/sim/session/catalog_measurement/replay.py"));
    command
}

#[test]
fn catalog_measurement_unit() {
    assert!(fixture().arg("unit").status().unwrap().success());
}
