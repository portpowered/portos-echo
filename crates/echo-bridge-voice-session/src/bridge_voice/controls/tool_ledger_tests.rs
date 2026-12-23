use super::*;

fn ledger_with(bytes: &[u8]) -> (tempfile::TempDir, Ledger) {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join(NAME), bytes).unwrap();
    let ledger = Ledger::open(directory.path()).unwrap();
    (directory, ledger)
}

fn read(directory: &tempfile::TempDir) -> String {
    fs::read_to_string(directory.path().join(NAME)).unwrap()
}

#[test]
fn a_torn_tail_is_truncated_and_reserved_nothing() {
    let (directory, mut ledger) = ledger_with(b"\"a\"\n\"b\"\n\"to\0\0\0");
    assert_eq!(
        ledger.opened(),
        Opened {
            torn_bytes: 6,
            ..Opened::default()
        }
    );
    assert_eq!(read(&directory), "\"a\"\n\"b\"\n");
    assert_eq!(ledger.reserve("a"), Err(ToolError::Denied));
    assert_eq!(ledger.reserve("to"), Ok(()));
    assert_eq!(read(&directory), "\"a\"\n\"b\"\n\"to\"\n");
}

#[test]
fn bad_lines_are_skipped_counted_and_traced() {
    let (directory, mut ledger) = ledger_with(b"\"a\"\n\0\0\0\n{}\n\"a\"\n\"\"\n\"b\"\n");
    let opened = ledger.opened();
    assert_eq!(
        opened,
        Opened {
            skipped: 4,
            ..Opened::default()
        }
    );
    assert_eq!(ledger.reserve("a"), Err(ToolError::Denied));
    assert_eq!(ledger.reserve("b"), Err(ToolError::Denied));
    assert_eq!(ledger.reserve("c"), Ok(()));
    let path = directory.path().join("trace");
    let mut trace = Trace::open(&path, "api_key").unwrap();
    Opened::default().record(&mut trace).unwrap();
    opened.record(&mut trace).unwrap();
    let row: serde_json::Value = serde_json::from_str(fs::read_to_string(path).unwrap().trim()).unwrap();
    assert_eq!(row["event"], "tool_ledger.repaired");
    assert_eq!(
        (row["torn_bytes"].as_u64(), row["skipped"].as_u64()),
        (Some(0), Some(4))
    );
}

#[test]
fn a_long_ledger_keeps_its_newest_keys_and_its_lock() {
    let mut lines = String::new();
    for index in 0..=LIMIT {
        lines.push_str(&format!("\"k{index}\"\n"));
    }
    let (directory, mut ledger) = ledger_with(lines.as_bytes());
    let dropped = LIMIT + 1 - KEEP;
    assert_eq!(
        ledger.opened(),
        Opened {
            compacted: dropped,
            ..Opened::default()
        }
    );
    assert_eq!(
        read(&directory),
        &lines[lines.find(&format!("\"k{dropped}\"")).unwrap()..]
    );
    assert!(!directory.path().join(COMPACTING).exists());
    assert!(matches!(Ledger::open(directory.path()), Err(ToolError::Transport)));
    assert_eq!(ledger.reserve(&format!("k{dropped}")), Err(ToolError::Denied));
    assert_eq!(ledger.reserve(&format!("k{LIMIT}")), Err(ToolError::Denied));
    assert_eq!(ledger.reserve("next"), Ok(()));
    assert_eq!(read(&directory).lines().count(), KEEP + 1);
}
