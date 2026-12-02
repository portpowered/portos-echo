use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

const VALID: &str = include_str!("../../../tests/scenarios/m0-harness.yaml");
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Session(PathBuf);

impl Session {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!(
            "echo-lab-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // The name carries this process id; one that already exists is a stale leftover of an
        // interrupted earlier process that had the same id (Windows reuses ids), never a live one.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path)?;
        Ok(Self(path))
    }

    fn write(&self, path: &str, content: &str) -> Result<(), Box<dyn std::error::Error>> {
        let destination = self.0.join(path);
        fs::create_dir_all(destination.parent().ok_or("missing parent")?)?;
        fs::write(destination, content)?;
        Ok(())
    }

    fn run(&self, args: &[&str]) -> Result<(Output, String), Box<dyn std::error::Error>> {
        let output = Command::new(env!("CARGO_BIN_EXE_echo-lab"))
            .args(args)
            .current_dir(&self.0)
            .output()?;
        let text = String::from_utf8(output.stdout.clone())?;
        Ok((output, text))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn m2_sim_rejects_unsupported_codex_launch() {
    let session = Session::new().unwrap();
    let lab = env!("CARGO_BIN_EXE_echo-lab");
    let scenario = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/scenarios/m2-live-connect.yaml");
    let output = Command::new(lab)
        .arg("run")
        .arg(scenario)
        .args(["--driver", "sim", "--bridge", lab, "--out", "result"])
        .env("ECHO_LAB_M2_CODEX_LAUNCH", "embeddedd")
        .current_dir(&session.0)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        output.stderr,
        b"echo-lab: m2: ECHO_LAB_M2_CODEX_LAUNCH must be unset or embedded\n"
    );
    assert_eq!(output.stdout, b"");
    assert!(!session.0.join("result/report.json").exists());
}

#[test]
fn explicit_files_continue_after_schema_parse_and_read_failures() {
    let session = Session::new().unwrap();
    session.write("valid file.yaml", VALID).unwrap();
    session
        .write("missing.yaml", &VALID.replace("milestone: M0\n", ""))
        .unwrap();
    session.write("broken.yaml", "steps: [").unwrap();
    let (output, text) = session
        .run(&[
            "validate",
            "missing.yaml",
            "broken.yaml",
            "absent.yaml",
            "valid file.yaml",
        ])
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text.contains("missing.yaml: /milestone:"), "{text}");
    assert!(text.contains("broken.yaml: :"));
    assert!(text.contains("absent.yaml: :"));
    assert!(text.ends_with("valid file.yaml: ok\n"));
    let (output, text) = session.run(&["validate", "valid file.yaml"]).unwrap();
    assert!(output.status.success());
    assert_eq!(text, "valid file.yaml: ok\n");
}

#[test]
fn discovery_is_sorted_and_never_vacuously_succeeds() {
    let session = Session::new().unwrap();
    let (output, text) = session.run(&["validate"]).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text.starts_with("tests/scenarios/: :"));
    fs::create_dir_all(session.0.join("tests/scenarios")).unwrap();
    assert_eq!(session.run(&["validate"]).unwrap().0.status.code(), Some(1));
    session.write("tests/scenarios/z.yaml", VALID).unwrap();
    session.write("tests/scenarios/a.yaml", VALID).unwrap();
    session.write("tests/scenarios/ignored.txt", "invalid").unwrap();
    let (output, text) = session.run(&["validate"]).unwrap();
    assert!(output.status.success());
    assert_eq!(text, "tests/scenarios/a.yaml: ok\ntests/scenarios/z.yaml: ok\n");
}

const TARGETS: &str = "fmt-check lint-rust lint-shape lint-deps lint-rules lint-scripts-web lint-docs test-unit test-contract test-sim build-host ci";

#[test]
fn m0_uses_real_make_dry_run_and_reports_every_check() {
    let session = Session::new().unwrap();
    session
        .write(
            "Makefile",
            &format!(".PHONY: {TARGETS}\n{TARGETS}:\n\ttouch executed\n"),
        )
        .unwrap();
    session.write(".github/workflows/ci.yml", "fixture").unwrap();
    let (output, text) = session.run(&["check", "--milestone", "M0"]).unwrap();
    assert!(output.status.success(), "{text}");
    assert_eq!(text.lines().count(), 13);
    for target in TARGETS.split_whitespace() {
        assert!(text.contains(&format!("{target}: ok\n")));
    }
    assert!(text.ends_with(".github/workflows/ci.yml: ok\n"));
    assert!(!Path::new(&session.0.join("executed")).exists());
    fs::remove_file(session.0.join(".github/workflows/ci.yml")).unwrap();
    let (output, text) = session.run(&["check", "--milestone", "M0"]).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text.matches(": ok\n").count(), 12);
    assert!(text.ends_with(".github/workflows/ci.yml: missing\n"));
    session.write(".github/workflows/ci.yml", "fixture").unwrap();
    session
        .write(
            "Makefile",
            &format!("{}:\n\ttouch executed\n", TARGETS.replace("fmt-check ", "")),
        )
        .unwrap();
    let (output, text) = session.run(&["check", "--milestone", "M0"]).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text.starts_with("fmt-check: fail:"));
    assert!(text.contains("ci: ok\n"));
    assert_eq!(text.lines().count(), 13);
}

#[test]
fn command_grammar_rejects_malformed_and_unsupported_requests() {
    let session = Session::new().unwrap();
    for args in [
        vec![],
        vec!["check"],
        vec!["check", "--milestone"],
        vec!["check", "--milestone", "M1"],
        vec!["check", "--milestone", "M9"],
        vec!["check", "--milestone", "M2", "extra"],
        vec!["check", "--milestone", "M0", "extra"],
        vec!["unknown"],
    ] {
        let (output, text) = session.run(&args).unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(text.starts_with("invalid arguments or unsupported milestone\n"));
    }
    let (output, text) = session.run(&["--help"]).unwrap();
    assert!(output.status.success());
    assert!(text.contains("echo-lab validate [paths...]\necho-lab check --milestone M0|M2|M3\n"));
    assert_eq!(fs::read_dir(&session.0).unwrap().count(), 0);
}

#[test]
fn m2_missing_scenario_returns_the_runner_error_without_success() {
    let session = Session::new().unwrap();
    let (output, text) = session.run(&["check", "--milestone", "M2"]).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(text, "");
    let error = String::from_utf8(output.stderr).unwrap();
    assert_eq!(error.trim(), "echo-lab: scenario: cannot read or parse YAML");
    assert_eq!(fs::read_dir(&session.0).unwrap().count(), 0);
}
