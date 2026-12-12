use super::*;
use serde_json::json;
use std::io::Write as _;

#[test]
fn bridge_trace_rotation_failure_retries_once_without_overflow() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let mut trace = Trace::blocked_for_test(&path).unwrap();
    let blocked = path.with_extension("1");
    let sentinel = blocked.join("sentinel");
    std::fs::write(&sentinel, "outside the trace family").unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(trace.record("rotation.retry", None, json!({})), Err(Error::Trace));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "outside the trace family");
    std::fs::remove_file(sentinel).unwrap();
    std::fs::remove_dir(&blocked).unwrap();
    trace.record("rotation.retry", None, json!({})).unwrap();
    let row: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(row["event"], "rotation.retry");
    assert_eq!(std::fs::read(&blocked).unwrap(), before);
    writeln!(
        std::io::stdout(),
        "rotation_fault=trace active_bytes_before_retry={} retry_count=1 sentinel=unchanged",
        before.len(),
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn bridge_trace_exact_boundary_and_third_rollover_evict_oldest() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let row = b"{\"elapsed_ms\":0,\"event\":\"rotation\",\"provider_auth_mode\":\"api_key\",\"seq\":0}\n";
    let config = TraceConfig {
        max_file_bytes: 2 * row.len() as u64,
        ..TraceConfig::default()
    };
    let mut trace = Trace::open_in(&path, "api_key", Controller::new(), config).unwrap();
    for seq in 0..7 {
        trace.record("rotation", None, json!({"seq":seq})).unwrap();
        if seq == 1 {
            assert_eq!(std::fs::metadata(&path).unwrap().len(), config.max_file_bytes);
            assert!(!path.with_extension("1").exists());
        }
    }
    for (path, expected) in [
        (path.with_extension("2"), vec![2, 3]),
        (path.with_extension("1"), vec![4, 5]),
        (path, vec![6]),
    ] {
        let seqs: Vec<_> = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, expected);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn bridge_trace_rejects_fifo_before_opening_it() {
    use std::os::unix::fs::FileTypeExt as _;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(Trace::open(&path, "api_key").err(), Some(Error::Trace));
    assert!(std::fs::symlink_metadata(path).unwrap().file_type().is_fifo());
}
