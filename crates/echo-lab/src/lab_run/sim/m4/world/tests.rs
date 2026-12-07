//! T3 native capture, screen, exact provider/MCP output and owned cleanup.
use super::*;
use std::io::Write;

async fn journey(negative: bool) {
    let (mut case, owners) = lifecycle::start(false, negative).await;
    let (completion, timing) = case.speak().await.unwrap();
    assert_eq!(completion, json!({"event":"bridge.run_completed","run_id":"run-1"}));
    assert_eq!(timing.captured, world::fixture().len() + 25600);
    assert_eq!(timing.played, 9600);
    // The sample is the wall time of local fakes at the harness's pace: it must
    // exist with the reply after the endpoint, and the device driver holds its
    // ceiling on real time (T5). No wall-clock budget decides this T3 test.
    let sample = timing.sample().unwrap();
    writeln!(std::io::stdout(), "M4_SAMPLE negative={negative} sample={sample:?}").unwrap();
    assert_eq!(case.close().await, Ok(()));
    assert_eq!(
        case.transcript.as_deref(),
        Some(if negative {
            super::super::FALLBACK
        } else {
            super::super::SUCCESS
        })
    );
    assert_trace(&case.trace);
    owners.closed(&case);
    assert_eq!(case.close().await, Ok(()));
}

#[tokio::test]
#[ignore = "T3 requires pinned hassmic-host, prebuilt bridge and offline Codex pin"]
async fn t3_m4_pinned_host_positive_finite_capture_screen_reply_and_cleanup() {
    journey(false).await;
}

#[tokio::test]
#[ignore = "T3 requires pinned hassmic-host, prebuilt bridge and offline Codex pin"]
async fn t3_m4_pinned_host_http500_finite_capture_screen_fallback_and_cleanup() {
    journey(true).await;
}

#[test]
fn destination_collision_fails_before_startup_and_preserves_previous_owner() {
    let owner = Root::new().unwrap();
    std::fs::write(owner.0.join("retained"), "previous owner").unwrap();
    assert_eq!(
        Root::create(owner.0.clone()).err(),
        Some("m2: cannot create private root".into())
    );
    assert_eq!(
        std::fs::read_to_string(owner.0.join("retained")).unwrap(),
        "previous owner"
    );
}

fn assert_trace(trace: &Trace) {
    let selectors = crate::lab_run::sim::selectors::parse(&[
        json!("delegation.created"),
        json!("item/tool/call {name: test.echo, count: 1}"),
        json!("tools/call {name: test.echo, count: 1}"),
        json!("delegation.context.append"),
    ])
    .unwrap();
    assert_eq!(
        crate::lab_run::sim::selectors::check(
            &super::super::golden::milestone_records(trace),
            &selectors,
            Some("run-1")
        ),
        Ok(())
    );
    for forbidden in ["synthetic-m4-key", "test-pair"] {
        assert!(!serde_json::to_string(&trace.records).unwrap().contains(forbidden));
    }
    // The owner's default-on payload amendment permits synthetic public text
    // only in the new diagnostics; legacy dispatch receipts still omit it.
    let tool = trace
        .records
        .iter()
        .find(|row| row["event"] == "delegation.tool")
        .unwrap();
    assert_eq!(tool["request"], json!({"text":"delegated echo"}));
    assert_eq!(tool["name"], "test.echo");
    for row in &trace.records {
        if !matches!(
            row["event"].as_str(),
            Some("delegation.created" | "delegation.tool" | "delegation.resolved")
        ) {
            assert!(!row.to_string().contains("delegated echo"));
        }
    }
}
