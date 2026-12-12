//! T3: actual CLI, production bridge, native host, isolated local provider.
use super::*;

fn scenario(session: &Session, contents: &str) {
    fs::write(session.0.join("scenario.yaml"), contents).unwrap();
}
const SCENARIO: &str = include_str!("../../../../../tests/scenarios/m3-full-duplex.yaml");

fn command(session: &Session) -> Command {
    let mut command = session.cli();
    command
        .current_dir(&session.0)
        .args(["scenario.yaml", "--driver", "sim", "--out", "artifacts"]);
    command
}

fn checked(session: &Session, output: &Output, result: &str) -> Value {
    assert_eq!(
        output.status.code(),
        Some(i32::from(result != "pass")),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = session.report();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(report["result"], result, "{stderr}");
    assert_eq!(report["checks"]["world_closed"], true, "{stderr}");
    session.owners_closed();
    // The collected CLI reports world_closed only after World::close joins
    // its relay/Live tasks and collects the bridge and native host. Private
    // lifecycle tests protect that per-owner boundary, including failed
    // collection. Reconnecting here would query a reusable address instead.
    assert!(!session.0.join("artifacts/m3.private").exists());
    let events = fs::read_to_string(session.0.join("artifacts/events.jsonl")).unwrap();
    assert!(!events.contains("synthetic-local-api"));
    assert!(!events.contains("synthetic-local-screen"));
    let endpoints: Vec<std::net::SocketAddr> = events
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|record| record["event"] == "sim.endpoint")
        .map(|record| record["address"].as_str().unwrap().parse().unwrap())
        .collect();
    assert_eq!(endpoints.len(), 5);
    for address in &endpoints[1..] {
        assert_eq!(address.ip(), std::net::Ipv4Addr::LOCALHOST);
    }
    report
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn m3_parallel_worlds_prove_overlap_cut_second_answer_and_native_mute() {
    let first = Session::new();
    let second = Session::new();
    for session in [&first, &second] {
        scenario(session, SCENARIO);
    }
    let a = command(&first)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let b = command(&second)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for (session, output) in [
        (&first, a.wait_with_output().unwrap()),
        (&second, b.wait_with_output().unwrap()),
    ] {
        let report = checked(session, &output, "pass");
        assert_eq!(report["checks"]["m3_duplex"], true);
        assert_eq!(report["checks"]["m3_mute"], true);
        assert_eq!(report["observations"].as_array().unwrap().len(), 1);
        let events = fs::read_to_string(session.0.join("artifacts/events.jsonl")).unwrap();
        // The cut and send-window values are wall time of two worlds sharing
        // the runner: recorded, never judged here. The device holds them (T5).
        for phrase in [
            "runs=1 inputs=2",
            "first_reply_played=true",
            "barge_in_cut_ms=",
            "barge_in_budget_ms=600",
            "reply_send_window_ms=200",
            "reply_bytes_after_cancel_window=",
            "second_answer_played=true",
            "muted_outbound_frames=0",
            "live_received_frame_delta=0",
        ] {
            assert!(events.contains(phrase), "{phrase}");
        }
    }
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn m3_missing_playback_expectation_fails_and_closes_private_world() {
    let session = Session::new();
    scenario(&session, &SCENARIO.replace("outcome: played", "outcome: absent"));
    let output = command(&session).output().unwrap();
    checked(&session, &output, "fail");
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected 1 occurrences, observed 0"));
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
#[allow(clippy::disallowed_methods, reason = "Host time for test")]
fn m3_caller_cancels_overlap_and_collects_children_without_inventing_answer() {
    let session = Session::new();
    scenario(&session, SCENARIO);
    let child = command(&session)
        .args(["--cancel-file", "cancel"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if fs::read_to_string(session.0.join("artifacts/events.jsonl")).is_ok_and(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .any(|v| v["event"] == "step_started" && v["step"] == 3)
        }) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "overlap never started");
        std::thread::yield_now();
    }
    fs::write(session.0.join("cancel"), "cancel").unwrap();
    let output = child.wait_with_output().unwrap();
    checked(&session, &output, "fail");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cancelled"));
}

// `run --all --driver sim` over this same file is test-sim-scenarios' job, so only the
// `check --milestone M3` mapping is exercised here.
#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn m3_check_milestone_executes_the_production_scenario() {
    let session = Session::new();
    let root = session.0.join("tests/scenarios");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("m3-full-duplex.yaml"), SCENARIO).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_echo-lab"))
        .current_dir(&session.0)
        .env("TMP", &session.0)
        .env("TEMP", &session.0)
        .env("TMPDIR", &session.0)
        .args(["check", "--milestone", "M3"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

const WATCH_FILE: &str = include_str!("../../../../../tests/scenarios/wake-watch-file.yaml");

fn wake_artifacts(session: &Session, contents: &str) -> Output {
    scenario(session, contents);
    // The bridge is also the exec role. Pass its real path so fixture cleanup
    // kills the exec process itself, without an adapter in between.
    let bridge = std::path::Path::new(env!("CARGO_BIN_EXE_echo-lab")).with_file_name("echo-bridge");
    command(session).arg("--bridge").arg(bridge).output().unwrap()
}

fn private_wake_lines(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            [
                "Wake marker",
                "context-only-fixture",
                "Build marker",
                "The synthetic marker is ready.",
                "Tell me I am back.",
                "ready.txt",
                "written through exec",
                "absent_seconds",
            ]
            .iter()
            .any(|marker| line.contains(marker))
                || (line.contains("job") && line.contains("synthetic"))
        })
        .count()
}

fn jsonl_records(text: &str) -> Vec<Value> {
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn event<'a>(rows: &'a [Value], name: &str) -> &'a Value {
    let matching: Vec<_> = rows.iter().filter(|row| row["event"] == name).collect();
    assert_eq!(matching.len(), 1, "expected one {name} event");
    matching[0]
}

fn assert_wake_artifacts(session: &Session, name: &str, expected: &Value) -> Vec<Value> {
    let root = session.0.join("artifacts");
    let events = fs::read_to_string(root.join("events.jsonl")).unwrap();
    let trace = fs::read_to_string(root.join("wake.trace.jsonl")).unwrap();
    let matches = (private_wake_lines(&events), private_wake_lines(&trace));
    assert_eq!(matches, (0, 0), "private wake matches in events and trace for {name}");

    let evidence = format!("sim.{name}");
    let events = jsonl_records(&events);
    let proof: Value = serde_json::from_str(event(&events, &evidence)["message"].as_str().unwrap()).unwrap();
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&proof[key], value, "{evidence}.{key}");
    }
    jsonl_records(&trace)
}

fn assert_wake_success(contents: &str, name: &str, steps: usize, expected: &Value) -> Vec<Value> {
    let session = Session::new();
    let output = wake_artifacts(&session, contents);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = session.report();
    assert_eq!(report["result"], "pass");
    assert_eq!(report["checks"]["world_closed"], true);
    assert_eq!(report["checks"][name], true);
    for index in 0..steps {
        assert_eq!(report["checks"][format!("step_{index}")], true);
    }
    assert_wake_artifacts(&session, name, expected)
}

fn assert_marker_command(trace: &[Value]) {
    let commands: Vec<_> = trace
        .iter()
        .filter(|row| row["event"] == "delegation.tool" && row["kind"] == "command")
        .collect();
    assert_eq!(commands.len(), 1);
    let command = commands[0];
    assert_eq!(command["name"], "command");
    assert_eq!(command["run_id"], "run-1");
    assert_eq!(command["status"], "completed");
    assert!(command.get("request").is_none());
    assert!(command.get("response").is_none());
}

fn file_watch_proof() -> Value {
    json!({"run_id":"run-1","armed":1,"fired":1,"delivered":1,"items":1,"speech_requests":0,
        "exact_provider_params":true,"marker_matched":true})
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_remote_idle() {
    assert_wake_success(
        include_str!("../../../../../tests/scenarios/wake-remote-idle.yaml"),
        "remote_wake",
        3,
        &json!({"delivery":"STARTED","state":"THINKING","run_id":"run-1","starts":1,
            "provider_wake_items":1,"agent_inputs":1,"reply_played":1,"reply_text_matched":true,
            "exact_provider_context":true,"context_in_transcript_or_trace":false}),
    );
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_remote_live() {
    assert_wake_success(
        include_str!("../../../../../tests/scenarios/wake-remote-live.yaml"),
        "remote_live_wake",
        6,
        &json!({"delivery":"DELIVERED","state":"LISTENING","same_session":true,"run_id":"run-1",
            "starts":1,"wake_items_before_played":0,"provider_wake_items":1,"speakable_requests":1,
            "reply_played":2,"reply_cut":0,"reply_text_matched":true,"exact_provider_context":true}),
    );
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_active_file() {
    let trace = assert_wake_success(WATCH_FILE, "file_watch", 2, &file_watch_proof());
    assert_marker_command(&trace);
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_parked_file() {
    assert_wake_success(
        include_str!("../../../../../tests/scenarios/wake-parked-file.yaml"),
        "parked_file_watch",
        3,
        &json!({"calls":2,"parked":1,"watches":1,"unparked_by":"wake","delivered_via":"start",
            "same_session":true,"park_run":"run-1","resume_run":"run-2","exact_provider_params":true}),
    );
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_presence() {
    assert_wake_success(
        include_str!("../../../../../tests/scenarios/wake-presence-back.yaml"),
        "parked_presence_watch",
        3,
        &json!({"calls":2,"parked_ms":40000,"method":"motion","delivered_via":"start",
            "same_session":true,"wake_deliveries":1,"parked_audio":0,"parked_images":0,
            "presence_facts_checked":true}),
    );
}

#[test]
#[ignore = "T3 requires prebuilt echo-bridge and pinned hassmic-host"]
fn t3_wake_artifact_privacy_failed_file() {
    let session = Session::new();
    let contents = WATCH_FILE.replace(
        "watch.fired {id: w_1, source: file, count: 1}",
        "watch.fired {id: w_1, source: file, count: 2}",
    );
    let output = wake_artifacts(&session, &contents);
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{error}");
    let report = session.report();
    assert_eq!(report["result"], "fail");
    assert_eq!(report["checks"]["step_0"], true);
    assert_eq!(report["checks"]["step_1"], false);
    assert_eq!(report["checks"]["world_closed"], true);
    assert_eq!(report["checks"]["file_watch"], true);

    let message = "trace expectation 1 (watch.fired): expected 2 occurrences, observed 1";
    assert!(error.contains(&format!("step 1: {message}")), "{error}");
    let events = fs::read_to_string(session.0.join("artifacts/events.jsonl")).unwrap();
    let failed = jsonl_records(&events);
    assert_eq!(event(&failed, "step_failed")["message"], message);
    let trace = assert_wake_artifacts(&session, "file_watch", &file_watch_proof());
    assert_marker_command(&trace);
}
