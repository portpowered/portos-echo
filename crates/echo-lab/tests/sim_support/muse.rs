//! T3 CLI witnesses through the prebuilt bridge and the lab's in-process Muse fake; no build in tests.
use super::{Session, Value, json};

#[test]
#[ignore = "T3 requires Linux, the prebuilt bridge and pinned hassmic-host"]
fn m7_cli_both_cases_and_seeded_wrong_terminal_count_publish_exact_reports() {
    let bridge = std::path::Path::new(env!("CARGO_BIN_EXE_echo-lab")).with_file_name("echo-bridge");
    for seeded in [false, true] {
        let session = Session::new();
        let original = include_str!("../../../../tests/scenarios/m7-muse.yaml");
        let scenario = if seeded {
            original.replace("status: completed}", "status: completed, count: 2}")
        } else {
            original.into()
        };
        std::fs::write(session.0.join("scenario.yaml"), scenario).unwrap();
        let output = session.command(bridge.to_str().unwrap()).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(i32::from(seeded)),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report = session.report();
        assert_eq!(report["result"], if seeded { "fail" } else { "pass" });
        assert_eq!(report["checks"]["world_closed"], true);
        assert_eq!(report["checks"]["step_1"], !seeded);
        check_cases(&session, &report, seeded).unwrap();
        if seeded {
            assert!(String::from_utf8_lossy(&output.stderr).contains("expected 2 occurrences, observed 1"));
        }
        for case in ["success", "no_report"] {
            assert!(!session.0.join(format!("artifacts/private-{case}")).exists());
        }
    }
}

fn check_cases(session: &Session, report: &Value, seeded: bool) -> Result<(), Box<dyn std::error::Error>> {
    let cases = report["observations"].as_array().ok_or("missing case observations")?;
    assert_eq!(cases.len(), if seeded { 1 } else { 2 });
    for (index, case) in cases.iter().enumerate() {
        check(case, index == 1);
        let name = case["case"].as_str().ok_or("missing M7 case name")?;
        let read = |kind| {
            let name = format!("m7-{name}-{kind}.json");
            assert!(
                report["evidence"]
                    .as_array()
                    .is_some_and(|evidence| evidence.contains(&json!(name)))
            );
            serde_json::from_slice(&std::fs::read(session.0.join("artifacts").join(name))?)
                .map_err(std::io::Error::from)
        };
        check_audio(&read("audible")?);
        check_native(&read("native")?, case);
    }
    Ok(())
}

fn check(case: &Value, negative: bool) {
    assert_eq!(case["case"], if negative { "no_report" } else { "success" });
    for field in [
        "delegation_count",
        "muse_submit_count",
        "terminal_count",
        "commentary_count",
        "spoken_reply_count",
        "gadget_submit_count",
    ] {
        assert_eq!(case[field], 1, "{field}");
    }
    for field in ["client_tool_call_count", "responses_request_count"] {
        assert_eq!(case[field], 0, "{field}");
    }
    check_terminal(case, negative);
}

fn check_native(native: &Value, case: &Value) {
    assert_eq!(native["appends"], json!([case["delegation_id"]]));
    assert_eq!(native["tool_output"], case["transcript"]);
    let catalog = json!([
        "extend_session",
        "end_session",
        "show_emotion",
        "list_emotes",
        "get_emote",
        "save_emote",
        "remove_emote",
        "play_audio",
        "stop_audio",
        "upload_file",
        "ask_muse",
        "set_timer",
        "set_schedule",
        "update_wake",
        "list_wakes",
        "cancel_wake",
        "start_loop",
        "stop_loop",
        "watch",
    ]);
    assert_eq!(
        native["models"],
        json!([{"outputs":0,"tools":catalog},{"outputs":1,"tools":catalog}])
    );
}

fn check_terminal(case: &Value, negative: bool) {
    assert_eq!(case["completed_count"], usize::from(!negative));
    assert_eq!(case["failed_count"], usize::from(negative));
    assert_eq!(case["reply_pcm_bytes"], 9600);
    assert_eq!(case["report_attempt_count"], usize::from(!negative));
    assert_eq!(case["report_accepted_count"], usize::from(!negative));
    assert_eq!(
        case["report_task_id"],
        if negative { json!("") } else { case["task_id"].clone() }
    );
    assert_eq!(case["retryable"], if negative { json!(false) } else { Value::Null });
    assert_eq!(
        case["transcript"],
        if negative {
            "Muse did not report a result in time"
        } else {
            "Muse test job completed"
        }
    );
}

fn check_audio(case: &Value) {
    assert_eq!(case["audibility"]["pcm_bytes"], 9600);
    assert!(
        case["audibility"]["nonzero_samples"]
            .as_u64()
            .is_some_and(|count| count >= 2400)
    );
    assert!(
        case["audibility"]["audible_samples"]
            .as_u64()
            .is_some_and(|count| count >= 2400)
    );
    assert!(
        case["audibility"]["host"]["nonzero_bytes"]
            .as_u64()
            .is_some_and(|count| count > 0)
    );
    let states = case["ui_states"]
        .as_array()
        .map(|states| states.iter().map(|state| state["state"].clone()).collect::<Vec<_>>());
    assert_eq!(
        states,
        Some(vec![
            json!("ready"),
            json!("listening"),
            json!("connected"),
            json!("thinking"),
            json!("speaking"),
            json!("connected"),
            json!("ready")
        ])
    );
}
