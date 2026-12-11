use super::{Timers, tests::fixture};
use crate::{
    bridge_endpoint::voice::Voice,
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
    bridge_wake::{CallInbox, Settlement, WakeMode},
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::AssistantState;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::{Instant, advance};

async fn live(trace: &Trace, run: impl AsyncFnOnce(Voice, SessionPort, CallInbox)) {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let id = voice.begin_remote(AssistantState::Listening).unwrap();
    voice.remote_admitted(&id);
    let port = scope(trace.world(), None, async {
        SessionPort::open(Instant::now(), Some(Duration::from_secs(12))).unwrap()
    })
    .await;
    let mut inbox = CallInbox::new(voice.live_wakes());
    inbox.bind_run(Some(port.token().clone()));
    run(voice, port, inbox).await;
}

fn arm(timers: &Timers, port: &SessionPort, every: u64, count: Option<u32>) -> Value {
    let mut args = json!({"label":"Loop","every_seconds":every,"max_minutes":1,"prompt":"Synthetic marker"});
    if let Some(count) = count {
        args["max_fires"] = json!(count);
    }
    timers
        .runner_tool("start_loop", &args, Some(port.token()))
        .unwrap()
        .unwrap()
        .content
}

#[tokio::test(start_paused = true)]
async fn loop_stop_delegate_is_scoped_to_the_live_run() {
    fixture_run(async |_, timers, voice, port, inbox| {
        let token = Some(port.token());
        let call = |name, args, run| timers.runner_tool(name, &args, run).unwrap().unwrap().content;
        let durable = call("set_timer", json!({"label":"Tea","in_seconds":120}), None);
        let first = arm(&timers, &port, 5, None);
        let second = arm(&timers, &port, 5, None);
        advance(Duration::from_secs(5)).await;
        timers.poll(&voice);
        for id in [&durable["id"], &first["id"]] {
            let stale = std::sync::Arc::new(());
            assert_eq!(call("stop_loop", json!({"id":id}), Some(&stale)), json!({"stopped":[]}));
        }
        assert_eq!(call("stop_loop", json!({"id":durable["id"]}), token), json!({"stopped":[]}));
        assert_eq!(call("stop_loop", json!({"id":first["id"]}), token), json!({"stopped":[first["id"]]}));
        assert_eq!(call("stop_loop", json!({"id":first["id"]}), token), json!({"stopped":[]}));
        assert_eq!(inbox.take().unwrap().wake.loop_id.unwrap().0, second["id"]);
        assert!(port.loop_hold().is_some());
        assert_eq!(call("stop_loop", json!({}), token), json!({"stopped":[second["id"]]}));
        assert_eq!(port.loop_hold(), None);
        let wakes = call("list_wakes", json!({}), token);
        assert_eq!(wakes["wakes"].as_array().unwrap().len(), 1);
        assert_eq!(wakes["wakes"][0]["id"], durable["id"]);
    })
    .await;
}

async fn fixture_run(test: impl AsyncFnOnce(Trace, Timers, Voice, SessionPort, CallInbox)) {
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    trace.tool_run(Some("run-fixture")).unwrap();
    let timers = fixture(&trace, private.path());
    live(&trace, async |voice, port, inbox| {
        test(trace.clone(), timers, voice, port, inbox).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn loop_ticks_project_one_identity_and_the_latest_ordinal() {
    fixture_run(async |_, timers, voice, port, inbox| {
        assert_eq!(
            arm(&timers, &port, 5, Some(4)),
            json!({"id":"w_1","label":"Loop","every":"5 s"})
        );
        for _ in 1..=4 {
            advance(Duration::from_secs(5)).await;
            assert!(timers.poll(&voice).is_empty());
        }
        let final_tick = inbox.take().unwrap();
        assert_eq!(final_tick.wake.loop_id.as_ref().unwrap().0, "w_1");
        assert_eq!(final_tick.wake.origin.name(), "loop");
        assert!(final_tick.wake.mode == WakeMode::InjectOnly && final_tick.wake.speak);
        assert!(final_tick.wake.text.ends_with("Synthetic marker (tick 4)"));
        assert!(inbox.take().is_none());
        final_tick.settle(Settlement::Delivered);
        timers.poll(&voice);
        assert_eq!(port.loop_hold(), None);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn loop_cap_ends_loop_and_releases_hold() {
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    trace.tool_run(Some("run-fixture")).unwrap();
    let timers = fixture(&trace, private.path());
    live(&trace, async |voice, port, inbox| {
        let opened = Instant::now();
        port.played(true).unwrap();
        port.listen_after_reply(Duration::from_secs(5)).unwrap();
        assert_eq!(arm(&timers, &port, 5, None)["id"], "w_1");
        assert_eq!(arm(&timers, &port, 70, None)["id"], "w_2");
        let cap = opened + Duration::from_secs(60);
        advance(Duration::from_secs(30)).await;
        timers.poll(&voice);
        assert_eq!(port.loop_hold(), Some(cap));
        assert!(inbox.pending());
        advance(Duration::from_secs(30)).await;
        timers.poll(&voice);
        assert!(!inbox.pending());
        assert_eq!(port.loop_hold(), None);
        let (deadline, wait) = port.listening_wait(opened + Duration::from_secs(5));
        assert_eq!(deadline, Some(opened + Duration::from_secs(5)));
        assert_eq!(
            port.wait_expired(wait, deadline, false, true),
            Ok(echo_core_api::SessionOutcome::WaitExpired)
        );
        timers.poll(&voice);
    })
    .await;
    trace.finish().unwrap();
    let rows = std::fs::read_to_string(path).unwrap();
    let stops: Vec<Value> = rows
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["event"] == "loop.stopped")
        .collect();
    assert_eq!(
        stops
            .iter()
            .map(|row| (&row["id"], &row["by"], &row["elapsed_ms"]))
            .collect::<Vec<_>>(),
        [
            (&json!("w_1"), &json!("cap"), &json!(60_000)),
            (&json!("w_2"), &json!("cap"), &json!(60_000))
        ]
    );
}
