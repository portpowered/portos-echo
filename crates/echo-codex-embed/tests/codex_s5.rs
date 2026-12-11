//! T3 public Rust client journey against embedded Codex and loopback fakes.
#![cfg(all(target_os = "linux", feature = "embedded"))]

#[path = "support/codex_journey.rs"]
mod journey;
use std::{error::Error, io::Write, path::Path, process::Command};

#[test]
fn t3_embedded_codex_local_call_and_delegation() -> Result<(), Box<dyn Error>> {
    if let Ok(config) = std::env::var("ECHO_CODEX_JOURNEY") {
        return journey::run(&config);
    }
    let support = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support");
    // Every probe owns its namespace, home and fakes: the two-session isolation
    // runs beside the single-session cases rather than before them.
    std::thread::scope(|scope| {
        let isolation = scope.spawn(|| run_isolation(&support).map_err(|error| error.to_string()));
        let jobs: Vec<_> = [
            "happy",
            "interrupt",
            "call-401",
            "call-503",
            "sideband-401",
            "responses-401",
        ]
        .into_iter()
        .map(|case| {
            let support = &support;
            scope.spawn(move || run_probe(support, case).map_err(|error| error.to_string()))
        })
        .collect();
        isolation.join().map_err(|_| "isolation thread failed")??;
        for job in jobs {
            job.join().map_err(|_| "probe thread failed")??;
        }
        Ok::<_, Box<dyn Error>>(())
    })?;
    Ok(())
}

#[test]
fn thread_tools_include_image_gen() -> Result<(), Box<dyn Error>> {
    image_probe("thread_tools_include_image_gen")
}

#[test]
fn edit_uses_last_snapshot_image_without_paths() -> Result<(), Box<dyn Error>> {
    image_probe("edit_uses_last_snapshot_image_without_paths")
}

fn image_probe(case: &str) -> Result<(), Box<dyn Error>> {
    if let Ok(config) = std::env::var("ECHO_CODEX_JOURNEY") {
        return journey::run(&config);
    }
    let support = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support");
    run_probe(&support, case)
}

fn run_isolation(support: &Path) -> Result<(), Box<dyn Error>> {
    let isolation = Command::new("python3")
        .arg(support.join("codex_isolation.py"))
        .arg(std::env::current_exe()?)
        .output()?;
    std::io::stdout().write_all(&isolation.stdout)?;
    assert!(
        isolation.status.success(),
        "isolation: {}",
        String::from_utf8_lossy(&isolation.stderr)
    );
    Ok(())
}

fn run_probe(support: &Path, case: &str) -> Result<(), Box<dyn Error>> {
    let output = Command::new("python3")
        .arg(support.join("codex_probe.py"))
        .arg(std::env::current_exe()?)
        .args(["--case", case])
        .output()?;
    std::io::stdout().write_all(&output.stdout)?;
    assert!(
        output.status.success(),
        "probe: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("PUBLIC_CLIENT_PASS"));
    Ok(())
}
