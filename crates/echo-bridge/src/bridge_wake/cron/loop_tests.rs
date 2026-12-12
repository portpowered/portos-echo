use super::{Timers, condition::Conditions, tests::fixture};
use crate::{
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
    bridge_wake::admission::Voice,
    bridge_wake::{CallInbox, Settlement, WakeMode},
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::AssistantState;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, advance};

pub(super) mod cloud;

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

async fn arm(timers: &Timers, port: &SessionPort, every: u64, count: Option<u32>) -> Value {
    let mut args = json!({"label":"Loop","every_seconds":every,"max_minutes":1,"prompt":"Synthetic marker"});
    if let Some(count) = count {
        args["max_fires"] = json!(count);
    }
    timers
        .runner_tool("start_loop", &args, Some(port.token()))
        .await
        .unwrap()
        .unwrap()
        .content
}

#[tokio::test(start_paused = true)]
async fn loop_stop_delegate_is_scoped_to_the_live_run() {
    let stops = fixture_run(async |_, timers, voice, port, inbox| {
        let token = Some(port.token());
        let stale = std::sync::Arc::new(());
        let call = async |name, args, run| timers.runner_tool(name, &args, run).await.unwrap().unwrap().content;
        let durable = call("set_timer", json!({"label":"Tea","in_seconds":120}), None).await;
        let first = arm(&timers, &port, 15, None).await;
        let second = arm(&timers, &port, 15, None).await;
        advance(Duration::from_secs(15)).await;
        timers.poll(&voice);
        for id in [&durable["id"], &first["id"]] {
            assert_eq!(
                call("stop_loop", json!({"id":id}), Some(&stale)).await,
                json!({"stopped":[]})
            );
        }
        assert_eq!(
            call("stop_loop", json!({"id":durable["id"]}), token).await,
            json!({"stopped":[]})
        );
        assert_eq!(
            call("stop_loop", json!({"id":first["id"]}), token).await,
            json!({"stopped":[first["id"]]})
        );
        assert_eq!(
            call("stop_loop", json!({"id":first["id"]}), token).await,
            json!({"stopped":[]})
        );
        assert_eq!(inbox.take().unwrap().wake.loop_id.unwrap().0, second["id"]);
        assert!(port.loop_hold().is_some());
        assert_eq!(
            call("stop_loop", json!({}), token).await,
            json!({"stopped":[second["id"]]})
        );
        assert_eq!(port.loop_hold(), None);
        let wakes = call("list_wakes", json!({}), token).await;
        assert_eq!(wakes["wakes"].as_array().unwrap().len(), 1);
        assert_eq!(wakes["wakes"][0]["id"], durable["id"]);
    })
    .await;
    assert_eq!(
        stops,
        [("w_2".into(), "delegate".into()), ("w_3".into(), "delegate".into())]
    );
}

pub(crate) async fn fixture_run(
    test: impl AsyncFnOnce(Trace, Timers, Voice, SessionPort, CallInbox),
) -> Vec<(String, String)> {
    fixture_with(|_| Conditions::default(), test).await
}

pub(crate) fn poll_fixture(timers: &Timers, voice: &Voice) -> usize {
    timers.poll(voice).len()
}

pub(super) async fn fixture_with(
    conditions: impl FnOnce(&std::path::Path) -> Conditions,
    test: impl AsyncFnOnce(Trace, Timers, Voice, SessionPort, CallInbox),
) -> Vec<(String, String)> {
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    trace.tool_run(Some("run-fixture")).unwrap();
    let mut timers = fixture(&trace, private.path());
    std::sync::Arc::get_mut(&mut timers.0).unwrap().conditions = conditions(private.path());
    live(&trace, async |voice, port, inbox| {
        timers.0.voice.set(voice.clone()).ok().unwrap();
        test(trace.clone(), timers, voice, port, inbox).await;
    })
    .await;
    trace.finish().unwrap();
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "loop.stopped")
        .map(|row| (row["id"].as_str().unwrap().into(), row["by"].as_str().unwrap().into()))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn loop_ticks_project_one_identity_and_the_latest_ordinal() {
    fixture_run(async |_, timers, voice, port, inbox| {
        assert_eq!(
            arm(&timers, &port, 15, Some(3)).await,
            json!({"id":"w_1","label":"Loop","every":"15 s"})
        );
        // Three ticks stay inside the fixture run's 60 s cap.
        for _ in 1..=3 {
            advance(Duration::from_secs(15)).await;
            assert!(timers.poll(&voice).is_empty());
        }
        let final_tick = inbox.take().unwrap();
        assert_eq!(final_tick.wake.loop_id.as_ref().unwrap().0, "w_1");
        assert_eq!(final_tick.wake.origin.name(), "loop");
        assert!(final_tick.wake.mode == WakeMode::InjectOnly && final_tick.wake.speak);
        assert!(final_tick.wake.text.ends_with("Synthetic marker (tick 3)"));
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
        timers.0.voice.set(voice.clone()).ok().unwrap();
        let opened = Instant::now();
        port.played(true).unwrap();
        port.listen_after_reply(Duration::from_secs(5)).unwrap();
        assert_eq!(arm(&timers, &port, 15, None).await["id"], "w_1");
        assert_eq!(arm(&timers, &port, 70, None).await["id"], "w_2");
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

async fn conditional(timers: &Timers, port: Option<&SessionPort>, until: &Value) -> Value {
    timers
        .runner_tool(
            "start_loop",
            &json!({"label":"Fixture","every_seconds":15,"prompt":"Marker","until":until,"max_minutes":1}),
            port.map(SessionPort::token),
        )
        .await
        .unwrap()
        .unwrap()
        .content
}

pub(super) async fn read_conditions(timers: &Timers, voice: &Voice, seconds: u64) -> usize {
    advance(Duration::from_secs(seconds)).await;
    let reads = timers.start_conditions();
    let count = reads.len();
    for read in reads {
        let (id, reading) = read.await.unwrap();
        timers.condition_read(voice, &id, reading);
    }
    timers.poll(voice);
    count
}

#[tokio::test(start_paused = true)]
async fn loop_file_changes_emit_one_final_tick_with_facts() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    for change in ["created", "modified", "removed"] {
        let file = root.join("fixture");
        if change != "created" {
            std::fs::write(&file, "fixture").unwrap();
        }
        let stops = fixture_with(
            |_| Conditions {
                home: Some(home.path().into()),
                cloud: None,
                workspace: None,
            },
            async |_, timers, voice, port, inbox| {
                assert_eq!(
                    conditional(
                        &timers,
                        Some(&port),
                        &json!({"source":"file","path":"fixture","change":change})
                    )
                    .await["id"],
                    "w_1",
                );
                assert_eq!(arm(&timers, &port, 70, None).await["id"], "w_2");
                assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
                assert!(!inbox.pending());
                if change == "removed" {
                    std::fs::remove_file(&file).unwrap();
                } else {
                    std::fs::write(&file, "new fixture").unwrap();
                }
                assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
                let stopped = timers
                    .runner_tool("stop_loop", &json!({"id":"w_1"}), Some(port.token()))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(stopped.content, json!({"stopped":[]}));
                assert_final_file_tick(&inbox, change);
                timers.poll(&voice);
                assert!(port.loop_hold().is_some());
                assert_eq!(read_conditions(&timers, &voice, 5).await, 0);
                assert!(!inbox.pending());
                let listed = timers
                    .runner_tool("list_wakes", &json!({}), Some(port.token()))
                    .await
                    .unwrap()
                    .unwrap()
                    .content;
                assert_eq!(listed["wakes"][0]["id"], "w_2");
                assert_eq!(listed["wakes"].as_array().unwrap().len(), 1);
            },
        )
        .await;
        assert_eq!(stops, [("w_1".into(), "condition".into())]);
    }
}

fn assert_final_file_tick(inbox: &CallInbox, change: &str) {
    let tick = inbox.take().unwrap();
    assert_eq!(tick.wake.loop_id.as_ref().unwrap().0, "w_1");
    assert!(tick.wake.text.ends_with("Marker (tick 1)"));
    assert_eq!(
        tick.wake.params.as_ref().unwrap()["fired"],
        json!({"path":"fixture","change":change})
    );
    tick.settle(Settlement::Delivered);
}

#[tokio::test(start_paused = true)]
async fn loop_refuses_bad_inputs_and_rechecks_replaced_ancestors() {
    use std::{fs, os::unix::fs::symlink};
    let home = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let dir = home.path().join("workspace/fixture");
    fs::create_dir_all(&dir).unwrap();
    fs::write(outside.path().join("file"), "outside fixture").unwrap();
    symlink(outside.path(), home.path().join("workspace/link")).unwrap();
    let stops = fixture_with(
        |_| Conditions {
            home: Some(home.path().into()),
            cloud: None,
            workspace: None,
        },
        async |_, timers, voice, port, inbox| {
            let file = |path| json!({"source":"file","path":path,"change":"created"});
            for (until, code) in [
                (json!({"source":"file","path":"fixture/file"}), "bad_arguments"),
                (file("../outside"), "outside_roots"),
                (file("link/file"), "outside_roots"),
                (json!({"source":"presence","state":"present"}), "unavailable"),
                (json!({"source":"cloud_task","task_id":"task_1"}), "unavailable"),
                (json!({"source":"cloud_task","task_id":"../task"}), "bad_arguments"),
            ] {
                assert_refused(&conditional(&timers, Some(&port), &until).await, code);
                assert_eq!(port.loop_hold(), None);
            }
            assert_refused(&conditional(&timers, None, &file("fixture/file")).await, "no_session");
            assert_refused(&arm(&timers, &port, 14, None).await, "period_too_short");
            assert_eq!(
                conditional(&timers, Some(&port), &file("fixture/file")).await["id"],
                "w_1"
            );
            fs::rename(&dir, dir.with_file_name("retired")).unwrap();
            symlink(outside.path(), &dir).unwrap();
            assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
            assert!(!inbox.pending());
            for expected in 2..=8 {
                assert_eq!(arm(&timers, &port, 70, None).await["id"], format!("w_{expected}"));
            }
            let hold = port.loop_hold();
            assert_refused(&arm(&timers, &port, 15, None).await, "too_many");
            assert_eq!(port.loop_hold(), hold);
            let stopped = timers
                .runner_tool("cancel_wake", &json!({"id":"w_1"}), Some(port.token()))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(stopped.content, json!({"id":"w_1","cancelled":true}));
            assert_eq!(read_conditions(&timers, &voice, 1).await, 0);
        },
    )
    .await;
    assert_eq!(stops, [("w_1".into(), "delegate".into())]);
}

fn assert_refused(result: &Value, code: &str) {
    assert_eq!(result["error"], code, "{result}");
    assert!(result["reason"].as_str().is_some_and(|reason| !reason.is_empty()));
}
