//! T3: the real trace API and a prebuilt configured bridge share retained files.
use super::*;
use echo_bridge::bridge_trace::Trace;
use std::{fs, os::unix::fs::PermissionsExt as _};

const MIB: u64 = 1024 * 1024;
const SIZE: u64 = 40 * MIB;
const ROW_BYTES: u64 = 4096;
const ROWS: u64 = SIZE / ROW_BYTES;

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn t3_trace_rotation_retains_forty_mib_and_configured_bridge_continues() {
    let fixture = Fixture::new("chatgpt");
    let path = fixture.directory.path().join("trace");
    let files = trace_family(&path);
    write_forty_mib(&path);
    let bytes = files.each_ref().map(|file| fs::metadata(file).unwrap().len());
    assert_eq!(bytes, [16 * MIB, 16 * MIB, 8 * MIB]);
    assert!(bytes.iter().sum::<u64>() <= 48 * MIB);
    let mut next = 0;
    for file in &files {
        assert_eq!(mode(file), 0o600);
        let raw = fs::read_to_string(file).unwrap();
        assert!(raw.ends_with('\n'));
        for line in raw.lines() {
            let row: Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["event"], "rotation.fixture");
            assert_eq!(row["id"], next.to_string());
            next += 1;
        }
    }
    assert_eq!(next, ROWS);
    writeln!(
        std::io::stdout(),
        "bytes_written={SIZE} retained_files={} retained_bytes={} last_event={}",
        files.len(),
        bytes.iter().sum::<u64>(),
        next - 1,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let listener = configure_peer(&fixture).await;
    boot_ready(&fixture, &listener).await;
    assert_eq!(mode(&path), 0o640);
    let rows = trace(&path);
    assert_eq!(rows[2047]["id"], "10239");
    assert_eq!(rows[2048]["event"], "bridge.started");
    assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 1);
}

fn write_forty_mib(path: &Path) {
    tokio::time::pause();
    let mut writer = Trace::open(path, "chatgpt").unwrap();
    let empty = json!({"elapsed_ms":0,"event":"rotation.fixture","id":"","padding":"","provider_auth_mode":"chatgpt"});
    let pad = "x".repeat(usize::try_from(ROW_BYTES).unwrap() - serde_json::to_vec(&empty).unwrap().len() - 1);
    for id in 0..ROWS {
        let id = id.to_string();
        let padding = &pad[..pad.len() - id.len()];
        writer
            .record("rotation.fixture", None, json!({"id":id,"padding":padding}))
            .unwrap();
    }
    drop(writer);
    tokio::time::resume();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn t3_trace_rotation_restart_retires_over_cap_files_and_repairs_tail() {
    let fixture = Fixture::new("chatgpt");
    let root = fixture.directory.path();
    let [older, recent, path] = trace_family(&root.join("trace"));
    let sentinel = root.join("unrelated");
    let listener = configure_peer(&fixture).await;
    boot_ready(&fixture, &listener).await;
    for file in [&older, &path] {
        fs::File::create(file).unwrap().set_len(MIB + 1).unwrap();
    }
    let eligible = b"{\"event\":\"rotation.fixture\",\"id\":\"eligible\"}\n";
    fs::write(&recent, [eligible.as_slice(), b"{\"event\":"].concat()).unwrap();
    fs::set_permissions(&recent, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(&sentinel, "unrelated").unwrap();
    let sentinel_mode = mode(&sentinel);
    let cfg = root.join("bridge.toml");
    let text = fs::read_to_string(&cfg).unwrap();
    fs::write(cfg, text.replace("[trace]", "[trace]\nmax_file_mib = 1")).unwrap();
    boot_ready(&fixture, &listener).await;
    assert!(!older.exists());
    assert_eq!(fs::read(&recent).unwrap(), eligible);
    assert_eq!(trace(&path)[0]["event"], "bridge.started");
    assert_eq!(mode(&recent), 0o640);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(fs::read_to_string(&sentinel).unwrap(), "unrelated");
    assert_eq!(mode(&sentinel), sentinel_mode);
    let active_bytes = fs::metadata(&path).unwrap().len();
    assert!(active_bytes <= MIB);
    writeln!(
        std::io::stdout(),
        "startup_cap_mib=1 active_bytes={active_bytes} recent_bytes={} oldest_retired=true active_mode=0600 recent_mode=0640",
        eligible.len(),
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn t3_trace_rotation_symlink_refuses_startup_and_removal_allows_retry() {
    let fixture = Fixture::new("chatgpt");
    let root = fixture.directory.path();
    let [older, _, path] = trace_family(&root.join("trace"));
    let sentinel = root.join("unrelated");
    fs::write(&sentinel, "unrelated").unwrap();
    let sentinel_mode = mode(&sentinel);
    std::os::unix::fs::symlink(&sentinel, &older).unwrap();
    let listener = configure_peer(&fixture).await;
    let output = tokio::time::timeout(OBSERVATION_TIMEOUT, command(&fixture).output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"echo-bridge: trace\n");
    assert!(!path.exists());
    assert_eq!(fs::read_to_string(&sentinel).unwrap(), "unrelated");
    assert_eq!(mode(&sentinel), sentinel_mode);
    fs::remove_file(older).unwrap();
    boot_ready(&fixture, &listener).await;
    assert_eq!(trace(&path)[0]["event"], "bridge.started");
    writeln!(
        std::io::stdout(),
        "startup_fault=trace retry_event=bridge.started sentinel=unchanged"
    )
    .unwrap();
}

fn trace_family(path: &Path) -> [PathBuf; 3] {
    [path.with_extension("2"), path.with_extension("1"), path.to_owned()]
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

async fn configure_peer(fixture: &Fixture) -> TcpListener {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    configure(fixture, listener.local_addr().unwrap().port());
    let path = fixture.directory.path().join("bridge.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{text}\n[clock]\nservers = []\n")).unwrap();
    listener
}

async fn boot_ready(fixture: &Fixture, listener: &TcpListener) {
    let mut process = Process::spawn(&mut command(fixture));
    let (mut satellite, _) = tokio::time::timeout(OBSERVATION_TIMEOUT, listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fixture::registration(&mut satellite).await,
        json!({"hassmic_failsafe_seconds":605})
    );
    assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
    bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
    assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
}
