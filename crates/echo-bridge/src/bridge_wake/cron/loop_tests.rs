use super::{Timers, condition::Conditions, tests::fixture};
use crate::{
    bridge_endpoint::voice::Voice,
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
    bridge_wake::{CallInbox, Settlement, WakeMode},
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::AssistantState;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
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
    let stops = fixture_run(async |_, timers, voice, port, inbox| {
        let token = Some(port.token());
        let stale = std::sync::Arc::new(());
        let call = |name, args, run| timers.runner_tool(name, &args, run).unwrap().unwrap().content;
        let durable = call("set_timer", json!({"label":"Tea","in_seconds":120}), None);
        let first = arm(&timers, &port, 5, None);
        let second = arm(&timers, &port, 5, None);
        advance(Duration::from_secs(5)).await;
        timers.poll(&voice);
        for id in [&durable["id"], &first["id"]] {
            assert_eq!(call("stop_loop", json!({"id":id}), Some(&stale)), json!({"stopped":[]}));
        }
        assert_eq!(
            call("stop_loop", json!({"id":durable["id"]}), token),
            json!({"stopped":[]})
        );
        assert_eq!(
            call("stop_loop", json!({"id":first["id"]}), token),
            json!({"stopped":[first["id"]]})
        );
        assert_eq!(
            call("stop_loop", json!({"id":first["id"]}), token),
            json!({"stopped":[]})
        );
        assert_eq!(inbox.take().unwrap().wake.loop_id.unwrap().0, second["id"]);
        assert!(port.loop_hold().is_some());
        assert_eq!(call("stop_loop", json!({}), token), json!({"stopped":[second["id"]]}));
        assert_eq!(port.loop_hold(), None);
        let wakes = call("list_wakes", json!({}), token);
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
        timers.0.voice.set(voice.clone()).ok().unwrap();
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

fn conditional(timers: &Timers, port: Option<&SessionPort>, until: &Value) -> Value {
    timers
        .runner_tool(
            "start_loop",
            &json!({"label":"Fixture","every_seconds":5,"prompt":"Marker","until":until,"max_minutes":1}),
            port.map(SessionPort::token),
        )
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
            },
            async |_, timers, voice, port, inbox| {
                assert_eq!(
                    conditional(
                        &timers,
                        Some(&port),
                        &json!({"source":"file","path":"fixture","change":change})
                    )["id"],
                    "w_1",
                );
                assert_eq!(arm(&timers, &port, 70, None)["id"], "w_2");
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
                    .unwrap()
                    .unwrap();
                assert_eq!(stopped.content, json!({"stopped":[]}));
                let tick = inbox.take().unwrap();
                assert_eq!(tick.wake.loop_id.as_ref().unwrap().0, "w_1");
                assert!(tick.wake.text.ends_with("Marker (tick 1)"));
                assert_eq!(
                    tick.wake.params.as_ref().unwrap()["fired"],
                    json!({"path":"fixture","change":change})
                );
                tick.settle(Settlement::Delivered);
                timers.poll(&voice);
                assert!(port.loop_hold().is_some());
                assert_eq!(read_conditions(&timers, &voice, 5).await, 0);
                assert!(!inbox.pending());
                let listed = timers
                    .runner_tool("list_wakes", &json!({}), Some(port.token()))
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
                assert_refused(&conditional(&timers, Some(&port), &until), code);
                assert_eq!(port.loop_hold(), None);
            }
            assert_refused(&conditional(&timers, None, &file("fixture/file")), "no_session");
            assert_refused(&arm(&timers, &port, 4, None), "period_too_short");
            assert_eq!(conditional(&timers, Some(&port), &file("fixture/file"))["id"], "w_1");
            fs::rename(&dir, dir.with_file_name("retired")).unwrap();
            symlink(outside.path(), &dir).unwrap();
            assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
            assert!(!inbox.pending());
            for expected in 2..=8 {
                assert_eq!(arm(&timers, &port, 70, None)["id"], format!("w_{expected}"));
            }
            let hold = port.loop_hold();
            assert_refused(&arm(&timers, &port, 5, None), "too_many");
            assert_eq!(port.loop_hold(), hold);
            let stopped = timers
                .runner_tool("cancel_wake", &json!({"id":"w_1"}), Some(port.token()))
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

pub(super) mod cloud {
    use super::*;
    use crate::bridge_cloud::Cloud;
    use echo_codex_embed::{
        CloudEnvironment, CloudError, CloudFuture, CloudTaskDetail, CloudTaskRow, CloudTasks, CreatedCloudTask,
        DiffCounts,
    };
    use std::collections::VecDeque;

    pub(in super::super) enum Status {
        Read(&'static str),
        WrongId,
        Error,
        Pending,
    }

    pub(in super::super) struct Reader {
        statuses: Mutex<VecDeque<Status>>,
        pub(in super::super) reads: Mutex<Vec<String>>,
    }

    impl Reader {
        fn unexpected<T: Send + 'static>(&self) -> CloudFuture<'_, T> {
            self.reads.lock().unwrap().push("unexpected operation".into());
            Box::pin(std::future::ready(Err(CloudError::Unavailable)))
        }
    }

    impl CloudTasks for Reader {
        fn environments(&self) -> CloudFuture<'_, Vec<CloudEnvironment>> {
            self.unexpected()
        }

        fn start<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> CloudFuture<'a, CreatedCloudTask> {
            self.unexpected()
        }

        fn tasks<'a>(&'a self, _: Option<&'a str>, _: u8) -> CloudFuture<'a, Vec<CloudTaskRow>> {
            self.unexpected()
        }

        fn task<'a>(&'a self, id: &'a str) -> CloudFuture<'a, CloudTaskDetail> {
            self.reads.lock().unwrap().push(id.into());
            match self.statuses.lock().unwrap().pop_front().unwrap() {
                Status::Pending => Box::pin(std::future::pending()),
                Status::Error => Box::pin(std::future::ready(Err(CloudError::NotFound))),
                outcome => Box::pin(std::future::ready(Ok(CloudTaskDetail {
                    id: if matches!(outcome, Status::WrongId) {
                        "other_task"
                    } else {
                        id
                    }
                    .into(),
                    status: match outcome {
                        Status::Read(status) => status,
                        _ => "ready",
                    },
                    title: String::new(),
                    attempt_status: "pending",
                    messages: vec![],
                    diff: DiffCounts::default(),
                    url: String::new(),
                }))),
            }
        }
    }

    pub(in super::super) fn reader(outcomes: impl IntoIterator<Item = Status>) -> (Conditions, Arc<Reader>) {
        let fake = Arc::new(Reader {
            statuses: Mutex::new(outcomes.into_iter().collect()),
            reads: Mutex::default(),
        });
        (
            Conditions {
                home: None,
                cloud: Some(Cloud::new(fake.clone(), None)),
            },
            fake,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn loop_cloud_waits_for_terminal_task_and_recovers_from_read_errors() {
        let (conditions, fake) = reader([Status::Error, Status::Read("unknown"), Status::Read("ready")]);
        let stops = fixture_with(
            |_| conditions,
            async |_, timers, voice, port, inbox| {
                assert_eq!(
                    conditional(&timers, Some(&port), &json!({"source":"cloud_task","task_id":"task_1"}))["id"],
                    "w_1"
                );
                assert_eq!(read_conditions(&timers, &voice, 14).await, 0);
                for (seconds, reads) in [(1, 1), (15, 2)] {
                    assert_eq!(read_conditions(&timers, &voice, seconds).await, 1);
                    assert!(
                        !inbox
                            .take()
                            .unwrap()
                            .wake
                            .params
                            .as_ref()
                            .is_some_and(|params| params.contains_key("fired"))
                    );
                    assert_eq!(fake.reads.lock().unwrap().len(), reads);
                }
                advance(Duration::from_secs(15)).await;
                let (id, reading) = timers.start_conditions().pop().unwrap().await.unwrap();
                timers.condition_read(&voice, &id, reading);
                let final_tick = inbox.take().unwrap();
                assert_eq!(final_tick.wake.loop_id.as_ref().unwrap().0, "w_1");
                assert_eq!(
                    final_tick.wake.params.as_ref().unwrap()["fired"],
                    json!({"taskId":"task_1","status":"ready"})
                );
                final_tick.settle(Settlement::Delivered);
                timers.poll(&voice);
                assert_eq!(port.loop_hold(), None);
                assert_eq!(read_conditions(&timers, &voice, 5).await, 0);
                assert!(!inbox.pending());
            },
        )
        .await;
        assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 3]);
        assert_eq!(stops, [("w_1".into(), "condition".into())]);
    }

    #[tokio::test(start_paused = true)]
    async fn loop_condition_in_flight_cannot_outlive_cap() {
        let (conditions, fake) = reader([Status::Pending, Status::Pending]);
        let stops = fixture_with(
            |_| conditions,
            async |_, timers, voice, port, inbox| {
                assert_eq!(
                    conditional(&timers, Some(&port), &json!({"source":"cloud_task","task_id":"task_1"}))["id"],
                    "w_1"
                );
                advance(Duration::from_secs(15)).await;
                let mut read = timers.start_conditions().pop().unwrap();
                assert!(futures_util::poll!(&mut read).is_pending());
                advance(Duration::from_secs(14)).await;
                assert!(timers.start_conditions().is_empty());
                advance(Duration::from_secs(1)).await;
                let (id, timed_out) = read.await.unwrap();
                timers.condition_read(&voice, &id, timed_out);
                assert!(!inbox.pending());
                assert!(port.loop_hold().is_some());
                advance(Duration::from_secs(20)).await;
                let mut read = timers.start_conditions().pop().unwrap();
                assert!(futures_util::poll!(&mut read).is_pending());
                advance(Duration::from_secs(10)).await;
                timers.poll(&voice);
                assert_eq!(port.loop_hold(), None);
                assert!(read.await.is_none());
                assert!(timers.start_conditions().is_empty());
                assert!(!inbox.pending());
            },
        )
        .await;
        assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 2]);
        assert_eq!(stops, [("w_1".into(), "cap".into())]);
    }
}
