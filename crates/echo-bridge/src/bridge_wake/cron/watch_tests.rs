use super::{
    Timers,
    condition::Conditions,
    loop_tests::{cloud::{Status, reader}, fixture_run, fixture_with, read_conditions},
};
use crate::bridge_world::SessionPort;
use serde_json::{Value, json};
use std::{fs, time::Duration};
use tokio::time::advance;

fn tool(timers: &Timers, port: &SessionPort, name: &str, args: Value) -> Value {
    timers.runner_tool(name, &args, Some(port.token())).unwrap_or_else(|| panic!("missing {name} tool")).unwrap().content
}

fn arm(timers: &Timers, port: &SessionPort, on: Value, seconds: u32) -> Value {
    tool(timers, port, "watch", json!({"label":"Marker","on":on,"prompt":"Marker observed","timeout_seconds":seconds,"params":{"job":"synthetic"}}))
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
        |_| Conditions { home: Some(home.path().into()), cloud: None },
        async |_, timers, voice, port, inbox| {
            assert_eq!(arm(&timers, &port, file("ready.txt", change), 10),
                json!({"id":"w_1","label":"Marker","state":"armed"}));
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
            assert_eq!(wake.params.unwrap()["fired"], json!({"path":"ready.txt","change":change}));
            assert_eq!(read_conditions(&timers, &voice, 1).await, 0);
            assert!(!inbox.pending());
        },
    ).await;
}

#[tokio::test(start_paused = true)]
async fn file_path_outside_roots_refused() {
    fixture_with(
        |home| Conditions { home: Some(home.into()), cloud: None },
        async |_, timers, _, port, _| {
            for path in ["../x", "/etc/hosts"] {
                assert_eq!(arm(&timers, &port, file(path, "created"), 10)["error"], "outside_roots");
            }
            assert_eq!(tool(&timers, &port, "list_wakes", json!({})), json!({"wakes":[]}));
        },
    ).await;
}

#[tokio::test(start_paused = true)]
async fn cloud_task_terminal_fires() {
    cloud_transition([Status::Read("running"), Status::Read("running"), Status::Read("completed")], "completed").await;
}

async fn cloud_transition(statuses: [Status; 3], terminal: &str) {
    let (conditions, fake) = reader(statuses);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(arm(&timers, &port, cloud_task(), 60)["state"], "armed");
            assert_eq!(read_conditions(&timers, &voice, 14).await, 0);
            for (seconds, fired) in [(1, false), (15, false), (15, true)] {
                assert_eq!(read_conditions(&timers, &voice, seconds).await, 1);
                assert_eq!(inbox.pending(), fired);
            }
            assert_eq!(inbox.take().unwrap().wake.params.unwrap()["fired"],
                json!({"taskId":"task_1","status":terminal}));
            assert_eq!(read_conditions(&timers, &voice, 15).await, 0);
            assert!(!inbox.pending());
        },
    ).await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"; 3]);
}

#[tokio::test(start_paused = true)]
async fn watch_timeout_fires_timed_out() {
    let (conditions, fake) = reader([Status::Pending]);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            let args = json!({"label":"Marker","on":cloud_task(),"prompt":"Expired","timeout_seconds":30,"speak":false});
            assert_eq!(tool(&timers, &port, "watch", args)["state"], "armed");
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
    ).await;
    assert_eq!(*fake.reads.lock().unwrap(), ["task_1"]);
}

#[tokio::test(start_paused = true)]
async fn watch_cancelled_at_session_end() {
    let (conditions, _) = reader([Status::Read("ready")]);
    fixture_with(
        |_| conditions,
        async |_, timers, voice, port, inbox| {
            assert_eq!(arm(&timers, &port, cloud_task(), 60)["state"], "armed");
            advance(Duration::from_secs(15)).await;
            let (id, reading) = timers.start_conditions().pop().unwrap().await.unwrap();
            port.finish_close(true).unwrap();
            timers.condition_read(&voice, &id, reading);
            assert_eq!(tool(&timers, &port, "list_wakes", json!({})), json!({"wakes":[]}));
            assert!(!inbox.pending());
        },
    ).await;
}

#[tokio::test(start_paused = true)]
async fn portos_watch_refused_unavailable() {
    fixture_run(async |_, timers, _, port, _| {
        let result = arm(&timers, &port, json!({"source":"portos","route":"light","attribute":"on"}), 10);
        assert_eq!(result["error"], "unavailable");
        assert_eq!(tool(&timers, &port, "list_wakes", json!({})), json!({"wakes":[]}));
    }).await;
}
