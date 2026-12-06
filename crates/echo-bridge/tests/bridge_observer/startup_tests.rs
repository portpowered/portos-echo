//! T3 startup and teardown regressions of the pinned host, through its Python suites.
use super::*;

// One nextest case per unittest class. Every class launches its own pinned hosts
// through the shared bind lock; a whole file in one case took 20-28 s of the
// 30 s slow-timeout on a loaded runner, and hit it when it lost the race.
// The ci profile's pinned-host-suites group runs these cases one at a time.
const STARTUP: &str = "tests/test_host_startup.py";
const TEARDOWN: &str = "tests/test_host_teardown.py";
const CLASSES: [(&str, &str); 5] = [
    (STARTUP, "Readiness"),
    (STARTUP, "StartupProcesses"),
    (TEARDOWN, "StopAccounting"),
    (TEARDOWN, "PinnedHost"),
    (TEARDOWN, "ControllerFailureBoundary"),
];

#[tokio::test]
#[ignore = "T3 consumes the prebuilt simulator through Python startup regressions"]
async fn pinned_host_startup_readiness_regressions() {
    pinned_host_class(STARTUP, "Readiness").await;
}

#[tokio::test]
#[ignore = "T3 consumes the prebuilt simulator through Python startup regressions"]
async fn pinned_host_startup_coordination_and_failure_regressions() {
    pinned_host_class(STARTUP, "StartupProcesses").await;
}

#[tokio::test]
#[ignore = "T3 consumes the prebuilt simulator through Python teardown regressions"]
async fn pinned_host_teardown_stop_accounting_regressions() {
    pinned_host_class(TEARDOWN, "StopAccounting").await;
}

#[tokio::test]
#[ignore = "T3 consumes the prebuilt simulator through Python teardown regressions"]
async fn pinned_host_teardown_and_resource_regressions() {
    pinned_host_class(TEARDOWN, "PinnedHost").await;
}

#[tokio::test]
#[ignore = "T3 consumes the prebuilt simulator through Python teardown regressions"]
async fn pinned_host_teardown_controller_failure_regressions() {
    pinned_host_class(TEARDOWN, "ControllerFailureBoundary").await;
}

#[test]
fn pinned_host_cases_cover_every_unittest_class() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for script in [STARTUP, TEARDOWN] {
        let source = std::fs::read_to_string(root.join(script)).unwrap();
        let found: Vec<&str> = source
            .lines()
            .filter_map(|line| line.strip_prefix("class ")?.strip_suffix("(unittest.TestCase):"))
            .collect();
        let listed: Vec<&str> = CLASSES
            .iter()
            .filter(|(file, _)| *file == script)
            .map(|(_, class)| *class)
            .collect();
        assert_eq!(found, listed, "{script}");
    }
}

async fn pinned_host_class(script: &str, class: &str) {
    let mut child = Command::new("python3")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args([script, "-v", class])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let started = tokio::time::Instant::now();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut transcript = Vec::new();
    // Forward each finished test as it lands: a slow-timeout then shows how far
    // the class got, and every run shows how long each test took.
    while let Some(line) = lines.next_line().await.unwrap() {
        let shown = diagnostics::safe(line.as_bytes());
        let elapsed = started.elapsed().as_secs_f64();
        writeln!(std::io::stderr(), "[{elapsed:6.2}s] {shown}").unwrap();
        transcript.extend_from_slice(line.as_bytes());
        transcript.push(b'\n');
    }
    let result = child.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{}", diagnostics::safe(&transcript));
    assert_eq!(result.stdout, [] as [u8; 0]);
    assert!(String::from_utf8(transcript).unwrap().trim_end().ends_with("OK"));
}
