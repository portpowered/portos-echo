use super::{
    Timers,
    condition::Conditions,
    loop_tests::{
        cloud::{Status, reader},
        fixture_run, fixture_with, read_conditions,
    },
};
use crate::bridge_world::{SessionPort, scope};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use tokio::time::{Instant, advance};

mod schema;
#[cfg(target_os = "linux")]
mod split_uid;

async fn tool(timers: &Timers, port: &SessionPort, name: &str, args: &Value) -> Value {
    timers
        .runner_tool(name, args, Some(port.token()))
        .await
        .unwrap()
        .unwrap()
        .content
}

async fn arm(timers: &Timers, port: &SessionPort, on: &Value, seconds: u32) -> Value {
    tool(
        timers,
        port,
        "watch",
        &json!({"label":"Marker","on":on,"prompt":"Marker observed","timeout_seconds":seconds,"params":{"job":"synthetic"}}),
    ).await
}

fn file(path: &str, change: &str) -> Value {
    json!({"source":"file","path":path,"change":change})
}

fn cloud_task() -> Value {
    json!({"source":"cloud_task","task_id":"task_1"})
}

#[tokio::test(start_paused = true)]
async fn file_created_fires_once() {
    file_transition("created").await;
}

async fn file_transition(change: &str) {
    let home = tempfile::tempdir().unwrap();
    let marker = home.path().join("workspace/ready.txt");
    fs::create_dir(marker.parent().unwrap()).unwrap();
    if change != "created" {
        fs::write(&marker, "first").unwrap();
    }
    fixture_with(
        |_| Conditions {
            home: Some(home.path().into()),
            cloud: None,
            workspace: None,
        },
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                arm(&timers, &port, &file("ready.txt", change), 10).await,
                json!({"id":"w_1","label":"Marker","state":"armed"})
            );
            assert!(!inbox.pending());
            assert_eq!(port.loop_hold(), None);
            if change != "created" {
                assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
                assert!(!inbox.pending());
            }
            if change == "removed" {
                fs::remove_file(&marker).unwrap();
            } else {
                fs::write(&marker, "new contents").unwrap();
            }
            assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
            let wake = inbox.take().unwrap().wake;
            assert_eq!(wake.origin.name(), "watch");
            assert_eq!(
                Value::Object(wake.params.unwrap()),
                json!({"job":"synthetic","fired":{"path":"ready.txt","change":change}})
            );
            assert_eq!(read_conditions(&timers, &voice, 1).await, 0);
            assert!(!inbox.pending());
        },
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn file_path_outside_roots_refused() {
    fixture_with(
        |home| Conditions {
            home: Some(home.into()),
            cloud: None,
            workspace: None,
        },
        async |_, timers, _, port, _| {
            for path in ["../x", "/etc/hosts"] {
                assert_eq!(
                    arm(&timers, &port, &file(path, "created"), 10).await["error"],
                    "outside_roots"
                );
            }
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await,
                json!({"wakes":[]})
            );
        },
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn cloud_task_terminal_fires() {
    cloud_transition(
        [
            Status::Read("running"),
            Status::Read("running"),
            Status::Read("completed"),
        ],
        "completed",
    )
    .await;
}

async fn cloud_transition(statuses: [Status; 3], terminal: &str) {
    let (conditions, fake) = reader(statuses);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["state"], "armed");
            assert_eq!(read_conditions(&timers, &voice, 14).await, 0);
            for (seconds, fired) in [(1, false), (15, false), (15, true)] {
                assert_eq!(read_conditions(&timers, &voice, seconds).await, 1);
                assert_eq!(inbox.pending(), fired);
            }
            assert_eq!(
                inbox.take().unwrap().wake.params.unwrap()["fired"],
                json!({"taskId":"task_1","status":terminal})
            );
            assert_eq!(read_conditions(&timers, &voice, 15).await, 0);
            assert!(!inbox.pending());
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 3]);
}

#[tokio::test(start_paused = true)]
async fn watch_timeout_fires_timed_out() {
    let (conditions, fake) = reader([Status::Pending]);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            let args =
                json!({"label":"Marker","on":cloud_task(),"prompt":"Expired","timeout_seconds":30,"speak":false});
            assert_eq!(tool(&timers, &port, "watch", &args).await["state"], "armed");
            advance(Duration::from_secs(15)).await;
            let mut read = timers.start_conditions().pop().unwrap();
            assert!(futures_util::poll!(&mut read).is_pending());
            advance(Duration::from_secs(14)).await;
            assert!(timers.start_conditions().is_empty());
            advance(Duration::from_secs(1)).await;
            timers.poll(&voice);
            let wake = inbox.take().unwrap().wake;
            assert!(!wake.speak);
            assert_eq!(wake.params.unwrap()["fired"], json!({"timedOut":true}));
            assert!(read.await.is_none());
            assert_eq!(read_conditions(&timers, &voice, 15).await, 0);
            assert!(!inbox.pending());
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"]);
}

#[tokio::test(start_paused = true)]
async fn watch_cancelled_at_session_end() {
    let (conditions, _) = reader([Status::Read("ready")]);
    fixture_with(
        |_| conditions,
        async |trace, timers, voice, port, mut inbox| {
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["state"], "armed");
            advance(Duration::from_secs(15)).await;
            let (id, reading) = timers.start_conditions().pop().unwrap().await.unwrap();
            drop(port);
            inbox.bind_run(None);
            let next = scope(trace.world(), None, async {
                SessionPort::open(Instant::now(), Some(Duration::from_secs(12))).unwrap()
            })
            .await;
            inbox.bind_run(Some(next.token().clone()));
            timers.condition_read(&voice, &id, reading);
            assert_eq!(
                tool(&timers, &next, "list_wakes", &json!({})).await,
                json!({"wakes":[]})
            );
            assert!(!inbox.pending());
        },
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn portos_watch_refused_unavailable() {
    fixture_run(async |_, timers, _, port, _| {
        let result = arm(
            &timers,
            &port,
            &json!({"source":"portos","route":"light","attribute":"on"}),
            10,
        )
        .await;
        assert_eq!(result["error"], "unavailable");
        assert_eq!(
            tool(&timers, &port, "list_wakes", &json!({})).await,
            json!({"wakes":[]})
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn watch_file_modified_and_removed_settle_once() {
    file_transition("modified").await;
    file_transition("removed").await;
}

#[tokio::test(start_paused = true)]
async fn watch_cloud_read_errors_and_mismatches_do_not_settle() {
    for terminal in ["ready", "applied", "error"] {
        cloud_transition([Status::Error, Status::WrongId, Status::Read(terminal)], terminal).await;
    }
}

#[tokio::test(start_paused = true)]
async fn watch_rechecks_symlinked_ancestors_without_firing() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("ready.txt"), "outside").unwrap();
    fixture_with(
        |home| {
            fs::create_dir_all(home.join("workspace/original")).unwrap();
            symlink(outside.path(), home.join("workspace/link")).unwrap();
            Conditions {
                home: Some(home.into()),
                cloud: None,
                workspace: None,
            }
        },
        async |_, timers, voice, port, inbox| {
            assert_eq!(
                arm(&timers, &port, &file("link/ready.txt", "created"), 10).await["error"],
                "outside_roots"
            );
            let home = timers.0.conditions.home.as_ref().unwrap();
            assert_eq!(
                arm(&timers, &port, &file("original/ready.txt", "created"), 10).await["id"],
                "w_1"
            );
            let original = home.join("workspace/original");
            fs::rename(&original, original.with_file_name("moved")).unwrap();
            symlink(outside.path(), original).unwrap();
            assert_eq!(read_conditions(&timers, &voice, 1).await, 1);
            assert!(!inbox.pending());
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await["wakes"][0]["id"],
                "w_1"
            );
        },
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn watch_refuses_deferred_and_malformed_inputs() {
    fixture_run(async |_, timers, _, port, _| {
        for (on, code) in [
            (
                json!({"source":"portos","route":"light","attribute":"on","equals":null}),
                "unavailable",
            ),
            (
                json!({"source":"portos","route":"light","event":"changed"}),
                "unavailable",
            ),
            (
                json!({"source":"presence","state":"left","min_absent_seconds":0}),
                "unavailable",
            ),
            (cloud_task(), "unavailable"),
            (
                json!({"source":"portos","route":"light","event":"changed","attribute":"on"}),
                "bad_arguments",
            ),
            (json!({"source":"presence","state":"other"}), "bad_arguments"),
            (json!({"source":"cloud_task","task_id":"../task"}), "bad_arguments"),
        ] {
            let result = arm(&timers, &port, &on, 10).await;
            assert_eq!(result["error"], code, "{result}");
            assert!(result["reason"].as_str().is_some_and(|reason| !reason.is_empty()));
        }
        for (key, value) in [
            ("params", json!([])),
            ("params", json!({"fired":{}})),
            ("params", json!({"large":"a".repeat(8192)})),
            ("timeout_seconds", json!(9)),
            ("timeout_seconds", json!(7201)),
            ("speak", json!(null)),
            ("other", json!(true)),
        ] {
            let mut args = json!({"label":"Marker","on":cloud_task(),"prompt":"Wait","timeout_seconds":10});
            args[key] = value;
            assert_eq!(tool(&timers, &port, "watch", &args).await["error"], "bad_arguments");
        }
        assert_eq!(
            tool(&timers, &port, "list_wakes", &json!({})).await,
            json!({"wakes":[]})
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn watch_session_quota_is_shared_and_stale_tokens_are_refused() {
    let (conditions, fake) = reader([]);
    fixture_with(
        |_| conditions,
        async |_, timers, _, port, _| {
            let args = json!({"label":"Marker","on":cloud_task(),"prompt":"Wait","timeout_seconds":10});
            let stale = std::sync::Arc::new(());
            for run in [None, Some(&stale)] {
                assert_eq!(
                    timers.runner_tool("watch", &args, run).await.unwrap().unwrap().content["error"],
                    "no_session"
                );
            }
            for index in 1..=7 {
                assert_eq!(arm(&timers, &port, &cloud_task(), 10).await["id"], format!("w_{index}"));
            }
            let loop_args = json!({"label":"Loop","every_seconds":60,"prompt":"Tick"});
            assert_eq!(tool(&timers, &port, "start_loop", &loop_args).await["id"], "w_8");
            assert_eq!(arm(&timers, &port, &cloud_task(), 10).await["error"], "too_many");
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await["wakes"]
                    .as_array()
                    .unwrap()
                    .len(),
                8
            );
        },
    )
    .await;
    assert!(fake.reads.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn watch_management_preserves_deadline_and_durable_timer() {
    let (conditions, fake) = reader([Status::Read("ready")]);
    fixture_with(
        |private| Conditions {
            home: Some(private.into()),
            ..conditions
        },
        async |trace, timers, voice, port, inbox| {
            let timer = tool(&timers, &port, "set_timer", &json!({"label":"Tea","in_seconds":120})).await;
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["id"], "w_2");
            let before = tool(&timers, &port, "list_wakes", &json!({})).await;
            assert_eq!(before["wakes"][0]["kind"], "watch");
            assert_eq!(before["wakes"][0]["state"], "armed");
            assert_eq!(before["wakes"][0]["id"], "w_2");
            assert_eq!(before["wakes"].as_array().unwrap().len(), 2);
            advance(Duration::from_secs(5)).await;
            let edit = json!({"id":"w_2","label":"Edited","prompt":"New prompt","params":{"edited":true}});
            assert_eq!(tool(&timers, &port, "update_wake", &edit).await, json!({"id":"w_2"}));
            let after = tool(&timers, &port, "list_wakes", &json!({})).await;
            assert_eq!(before["wakes"][0]["next"], after["wakes"][0]["next"]);
            assert_eq!(after["wakes"][0]["label"], "Edited");
            assert_eq!(read_conditions(&timers, &voice, 10).await, 1);
            let wake = inbox.take().unwrap().wake;
            assert!(wake.text.contains("\"Edited\"") && wake.text.lines().any(|line| line == "New prompt"));
            assert_eq!(
                Value::Object(wake.params.unwrap()),
                json!({"edited":true,"fired":{"taskId":"task_1","status":"ready"}})
            );
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["id"], "w_3");
            for cancelled in [true, false] {
                assert_eq!(
                    tool(&timers, &port, "cancel_wake", &json!({"id":"w_3"})).await,
                    json!({"id":"w_3","cancelled":cancelled})
                );
            }
            assert_eq!(read_conditions(&timers, &voice, 15).await, 0);
            assert!(!inbox.pending());
            let listed = tool(&timers, &port, "list_wakes", &json!({})).await;
            assert_eq!(listed["wakes"].as_array().unwrap().len(), 1);
            assert_eq!(listed["wakes"][0]["id"], timer["id"]);
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["id"], "w_4");
            let private = timers.0.conditions.home.as_deref().unwrap();
            let restored = super::tests::fixture(&trace, private);
            assert_eq!(tool(&restored, &port, "list_wakes", &json!({})).await, listed);
            advance(Duration::from_secs(120)).await;
            assert_eq!(
                restored.due().iter().map(|due| due.id.0.as_str()).collect::<Vec<_>>(),
                ["w_1"]
            );
            assert!(restored.due().is_empty());
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"]);
}

#[tokio::test(start_paused = true)]
async fn watch_deadline_precedes_a_matching_read_at_the_same_instant() {
    let (conditions, _) = reader([Status::Read("ready")]);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(arm(&timers, &port, &cloud_task(), 30).await["state"], "armed");
            advance(Duration::from_secs(15)).await;
            let (id, reading) = timers.start_conditions().pop().unwrap().await.unwrap();
            advance(Duration::from_secs(15)).await;
            timers.condition_read(&voice, &id, reading);
            assert_eq!(
                inbox.take().unwrap().wake.params.unwrap()["fired"],
                json!({"timedOut":true})
            );
            assert!(timers.poll(&voice).is_empty() && !inbox.pending());
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await,
                json!({"wakes":[]})
            );
        },
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn watch_does_not_retry_after_full_inbox() {
    use crate::bridge_wake::{PendingWake, Wake, WakeMode, WakeOrigin};

    let (conditions, fake) = reader([Status::Read("ready")]);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            for index in 0..8 {
                let filler = Wake {
                    origin: WakeOrigin::Local,
                    text: format!("Queued {index}"),
                    params: None,
                    speak: false,
                    mode: WakeMode::InjectOnly,
                    loop_id: None,
                };
                assert!(
                    voice
                        .live_wakes()
                        .enqueue_for(PendingWake::new(filler, None, None), Some(port.token()))
                        .is_ok()
                );
            }
            assert_eq!(arm(&timers, &port, &cloud_task(), 60).await["id"], "w_1");
            assert_eq!(read_conditions(&timers, &voice, 15).await, 1);
            for index in 0..8 {
                assert_eq!(inbox.take().unwrap().wake.text, format!("Queued {index}"));
            }
            assert!(!inbox.pending());
            assert_eq!(read_conditions(&timers, &voice, 60).await, 0);
            assert!(!inbox.pending());
            assert_eq!(
                tool(&timers, &port, "list_wakes", &json!({})).await,
                json!({"wakes":[]})
            );
        },
    )
    .await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"]);
}

#[tokio::test(start_paused = true)]
async fn presence_looking_refused_without_head_model() {
    fixture_run(async |_, timers, _, port, _| {
        for state in ["looking", "present"] {
            let condition = json!({"source":"presence","state":state});
            let watch = arm(&timers, &port, &condition, 120).await;
            let looping = tool(
                &timers,
                &port,
                "start_loop",
                &json!({
                    "label":"Wait","every_seconds":5,"prompt":"Check.","until":condition
                }),
            )
            .await;
            for result in [watch, looping] {
                assert_eq!(result["error"], "unavailable");
                assert_eq!(
                    result["reason"],
                    "The camera can check arrived and left with motion detection."
                );
            }
        }
        assert_eq!(
            tool(&timers, &port, "list_wakes", &json!({})).await,
            json!({"wakes":[]})
        );
    })
    .await;
}
