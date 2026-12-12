//! T1: a silent Live voice's retry on in-memory JSONL IO, fake peers and a
//! paused clock.
use super::{Server, deadline, fixture, notification, options, read, thread, write};
use crate::{
    bridge_codex::{MediaCall, fixture::voice},
    bridge_endpoint::voice::Voice as Admission,
    bridge_trace::Trace,
    bridge_voice::{ServeNotice, timer_generation_fixture},
    bridge_wake::cron::{Timers, quiet_timer_fixture, scope, timer_fixture_at},
};
use echo_contracts::endpoint::AssistantState;
use echo_link::fake::Observer;
use echo_media::PeerState;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    sync::{Notify, watch},
    time::{Instant, timeout, timeout_at},
};

#[path = "voice_retry_tests/shutdown.rs"]
mod shutdown;

#[tokio::test(start_paused = true)]
async fn quiet_timer_starts_idle_call_with_stored_item_and_no_response_request() {
    let (test, mut timers) = TimerRetry::armed().await;
    let mut due = test.armed_at + Duration::from_secs(60);
    for (attempt, interval) in [(1, 10), (2, 30)] {
        due = test.fail_generation(timers, due, attempt, interval).await;
        timers = test.reload();
    }
    let mut screen = timers.screen_wakes();
    let saved = test.saved();
    let admission = Admission::default();
    admission.observe(&ServeNotice::Ready).unwrap();
    let (mut io, mut server) = fixture();
    let (peer, _frames) = voice(None);
    let client = async {
        let start = timeout_at(due + Duration::from_secs(1), admission.next_start())
            .await
            .unwrap();
        assert_eq!(start.received, due);
        assert_quiet_claim(&saved, 3);
        assert_eq!(start.text_state(), AssistantState::Listening);
        let run = start.admit("quiet-session", false);
        let mut call = MediaCall::new(&mut io, peer);
        call.set_setup_trace(test.trace.clone());
        let (opened, settled) = run.scope(call.start_with_opening(&options(), vec![], deadline())).await;
        opened?;
        let _ = settled.unwrap().await;
        call.close(deadline()).await
    };
    let (closed, items) = Box::pin(scope(Some((timers, &admission)), async {
        let result = tokio::join!(client, quiet_call_items(&mut server));
        timeout(Duration::from_secs(1), screen.wait_for(|wakes| wakes.timers.is_empty()))
            .await
            .unwrap()
            .unwrap();
        result
    }))
    .await;
    assert_eq!(closed, Ok(()));
    let context = concat!(
        "[Wake w_1 · timer \"Tea\" · fired 06:51 · armed 06:50 by the voice]\n", // lint-rules: allow-literal synthetic time fixture
        "Timer \"Tea\" is done.\n(set 06:50 Mon, Europe/London, label Tea)\n\n", // lint-rules: allow-literal synthetic time fixture
        "Parameters (for you, never read aloud):\n```json\n{\n  \"kind\": \"fixture\"\n}\n```"
    );
    assert_eq!(
        items,
        json!([{"role":"developer","text":"Live prompt"},{"role":"user","text":context}])
    );
    assert_quiet_timer_trace(&test.private.path().join("trace"));
    assert_eq!(timer_entries(&saved), json!([]));
}

#[tokio::test(start_paused = true)]
async fn timer_drops_once_after_four_failed_voice_generations() {
    let (test, mut timers) = TimerRetry::armed().await;
    let mut due = test.armed_at + Duration::from_secs(60);
    for (attempt, interval) in [(1, 10), (2, 30), (3, 60), (4, 0)] {
        due = test.fail_generation(timers, due, attempt, interval).await;
        timers = test.reload();
    }
    let (mut io, _server) = fixture();
    let (peer, _frames) = voice(None);
    let (_stop, stopping) = watch::channel(false);
    let work = timer_generation_fixture(
        &mut io,
        peer,
        timers,
        (test.trace.clone(), stopping, Observer::default()),
    );
    assert!(timeout(Duration::from_secs(120), Box::pin(work)).await.is_err());
    assert_eq!(timer_entries(&test.saved()), json!([]));
    let rows = test.rows();
    let outcomes = rows.iter().filter_map(|row| match row["event"].as_str() {
        Some("wake.start_failed") => Some(json!([row["origin"], row["attempt"]])),
        Some("wake.dropped") => Some(json!([row["origin"], row["reason"]])),
        Some("wake.delivered") => Some(row.clone()),
        _ => None,
    });
    assert_eq!(
        outcomes.collect::<Vec<_>>(),
        [
            json!(["timer", 1]),
            json!(["timer", 2]),
            json!(["timer", 3]),
            json!(["timer", 4]),
            json!(["timer", "start_failed"]),
        ]
    );
    assert_eq!(rows.iter().filter(|row| row["event"] == "wake.received").count(), 4);
}

struct TimerRetry {
    private: tempfile::TempDir,
    trace: Trace,
    armed_at: Instant,
}

impl TimerRetry {
    async fn armed() -> (Self, Timers) {
        let private = tempfile::tempdir().unwrap();
        let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
        let timers = quiet_timer_fixture(&trace, private.path()).await.unwrap();
        (
            Self {
                private,
                trace,
                armed_at: Instant::now(),
            },
            timers,
        )
    }

    fn saved(&self) -> PathBuf {
        self.private.path().join("cron/wakes.json")
    }

    fn wall_time(&self, at: Instant) -> jiff::Timestamp {
        let epoch = "2026-12-07T06:50:00Z".parse::<jiff::Timestamp>().unwrap();
        epoch.checked_add(at - self.armed_at).unwrap()
    }

    fn reload(&self) -> Timers {
        timer_fixture_at(
            &self.trace,
            self.private.path(),
            &self.wall_time(Instant::now()).to_string(),
        )
        .unwrap()
    }

    fn rows(&self) -> Vec<Value> {
        std::fs::read_to_string(self.private.path().join("trace"))
            .unwrap()
            .lines()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect()
    }

    async fn fail_generation(&self, timers: Timers, due: Instant, attempt: usize, interval: u64) -> Instant {
        let (mut io, mut server) = fixture();
        let (mut peer, _frames) = voice(None);
        let applied = Arc::new(Notify::new());
        peer.held_answer = Some(applied.clone());
        let states = peer.states.clone();
        let (_stop, stopping) = watch::channel(false);
        let work = timer_generation_fixture(
            &mut io,
            peer,
            timers,
            (self.trace.clone(), stopping, Observer::default()),
        );
        let remote = async {
            quiet_start(&mut server, |start| {
                assert_eq!(Instant::now(), due);
                assert_quiet_claim(&self.saved(), attempt);
                assert!(
                    start["params"]["initialItems"][1]["text"]
                        .as_str()
                        .unwrap()
                        .starts_with("[Wake w_1")
                );
            })
            .await;
            applied.notified().await;
            tokio::time::advance(Duration::from_secs(1)).await;
            states.send_replace(PeerState::Failed);
        };
        let (result, ()) = timeout_at(
            due + Duration::from_secs(5),
            Box::pin(async { tokio::join!(Box::pin(work), remote) }),
        )
        .await
        .unwrap();
        assert_eq!(result, Err(crate::Error::Unavailable));
        let rows = self.rows();
        let failed = rows.iter().rfind(|row| row["event"] == "call.start_failed").unwrap();
        assert_eq!(
            json!([failed["stage"], failed["cause"]]),
            json!(["answer_applied", "peer_failed"])
        );
        let settled = rows.last().unwrap();
        if interval == 0 {
            assert_eq!(settled["event"], "wake.dropped");
            assert_eq!(timer_entries(&self.saved()), json!([]));
        } else {
            assert_eq!(settled["attempt"], attempt);
            assert_eq!(settled["elapsed_ms"], failed["elapsed_ms"]);
            let entries = timer_entries(&self.saved());
            assert_eq!(entries.as_array().unwrap().len(), 1);
            assert_eq!(entries[0]["id"], "w_1");
            assert_eq!(entries[0]["claim"], json!({"attempt":attempt + 1}));
            let next = due + Duration::from_secs(1 + interval);
            assert_eq!(entries[0]["next_due"], self.wall_time(next).to_string());
        }
        due + Duration::from_secs(1 + interval)
    }
}

fn assert_quiet_timer_trace(path: &std::path::Path) {
    let rows = std::fs::read_to_string(path).unwrap();
    let outcomes = rows
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| {
            matches!(
                row["event"].as_str(),
                Some("wake.start_failed" | "wake.delivered" | "wake.dropped")
            )
        })
        .map(|row| json!([row["event"], row["origin"], row["attempt"], row["via"]]))
        .collect::<Vec<_>>();
    assert_eq!(
        outcomes,
        [
            json!(["wake.start_failed", "timer", 1, null]),
            json!(["wake.start_failed", "timer", 2, null]),
            json!(["wake.delivered", "timer", null, "start"])
        ]
    );
    assert_eq!(rows.matches("call.response_requested").count(), 0);
    assert!(!rows.contains("Timer \"Tea\" is done."));
}

fn assert_quiet_claim(path: &std::path::Path, attempt: usize) {
    let entries = timer_entries(path);
    assert_eq!(entries.as_array().unwrap().len(), 1);
    assert_eq!(entries[0]["id"], "w_1");
    assert_eq!(entries[0]["claim"]["attempt"], attempt);
    assert!(entries[0]["claim"]["since"].is_string());
}

fn timer_entries(path: &std::path::Path) -> Value {
    serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap()["entries"].clone()
}

async fn quiet_call_items(server: &mut Server) -> Value {
    let start = quiet_start(server, |_| {}).await;
    let stop = read(server).await;
    assert_eq!(stop["method"], "thread/realtime/stop");
    write(server, json!({"id":stop["id"],"result":{}})).await;
    notification(server, "thread/realtime/closed", json!({"threadId":"thread-1"})).await;
    start["params"]["initialItems"].clone()
}

async fn quiet_start(server: &mut Server, inspect: impl FnOnce(&Value)) -> Value {
    thread(server).await;
    let start = read(server).await;
    assert_eq!(start["method"], "thread/realtime/start");
    inspect(&start);
    write(server, json!({"id":start["id"],"result":{}})).await;
    notification(
        server,
        "thread/realtime/sdp",
        json!({"threadId":"thread-1","sdp":"fixture-answer"}),
    )
    .await;
    start
}
