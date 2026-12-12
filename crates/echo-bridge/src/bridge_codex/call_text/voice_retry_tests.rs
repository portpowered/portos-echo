//! T1: a silent Live voice's retry on in-memory JSONL IO, fake peers and a
//! paused clock.
use super::{
    super::super::super::{
        MediaCall,
        call_tests::{Server, deadline, fixture, notification, options, read, thread, write},
    },
    super::tests::answer_then_start,
    VOICE_WAIT,
};
use crate::{
    bridge_endpoint::voice::Voice as Admission,
    bridge_trace::Trace,
    bridge_voice::{ServeNotice, timer_generation_fixture},
    bridge_wake::cron::{Timers, quiet_timer_fixture, scope, timer_fixture_at},
};
use echo_contracts::endpoint::AssistantState;
use echo_link::fake::Observer;
use echo_media::{DropCounts, MediaPeer, PcmFrame, PeerConfig, PeerState, Renewal, SetupObserver};
use serde_json::{Value, json};
use std::{
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, watch},
    time::{Instant, timeout, timeout_at},
};

#[path = "voice_retry_tests/live_wake.rs"]
mod live_wake;
#[path = "voice_retry_tests/shutdown.rs"]
mod shutdown;
#[path = "voice_retry_tests/silent_frames.rs"]
mod silent_frames;

/// A voice's media: connects on its answer and yields only queued frames;
/// renews once into its spare, whose offer is `retry-offer`.
struct Voice {
    states: watch::Sender<PeerState>,
    audio: mpsc::Receiver<PcmFrame>,
    spare: Mutex<Option<Box<Voice>>>,
    held_answer: Option<Arc<Notify>>,
}

fn voice(spare: Option<Voice>) -> (Voice, mpsc::Sender<PcmFrame>) {
    let (frames, audio) = mpsc::channel(4);
    let states = watch::channel(PeerState::New).0;
    let spare = Mutex::new(spare.map(Box::new));
    (
        Voice {
            states,
            audio,
            spare,
            held_answer: None,
        },
        frames,
    )
}

impl MediaPeer for Voice {
    fn create(_: PeerConfig) -> impl Future<Output = Result<Self, echo_media::Error>> {
        std::future::ready(Err(echo_media::Error::InvalidConfig))
    }
    fn offer(&self) -> impl Future<Output = Result<String, echo_media::Error>> {
        self.states.send_replace(PeerState::Connecting);
        std::future::ready(Ok("fixture-offer".into()))
    }
    fn apply_answer(&self, _: &str) -> impl Future<Output = Result<(), echo_media::Error>> {
        if let Some(applied) = &self.held_answer {
            applied.notify_one();
        } else {
            self.states.send_replace(PeerState::Connected);
        }
        std::future::ready(Ok(()))
    }
    fn states(&self) -> watch::Receiver<PeerState> {
        self.states.subscribe()
    }
    fn observe_setup(&self, _: SetupObserver) -> Result<(), echo_media::Error> {
        Ok(())
    }
    fn send(&self, _: PcmFrame) -> Result<(), echo_media::Error> {
        Ok(())
    }
    async fn recv(&mut self) -> Result<Option<PcmFrame>, echo_media::Error> {
        Ok(self.audio.recv().await)
    }
    fn dropped_frames(&self) -> DropCounts {
        DropCounts::default()
    }
    fn close(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        self.states.send_replace(PeerState::Closed);
        std::future::ready(Ok(()))
    }
    fn renew(&self, _: Option<SetupObserver>) -> Option<Renewal<Self>> {
        let spare = self.spare.lock().unwrap().take()?;
        spare.states.send_replace(PeerState::Connecting);
        Some(tokio::spawn(async move { Ok((*spare, "retry-offer".into())) }))
    }
}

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
        call.call.setup_trace = Some(test.trace.clone());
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

/// The voice stays silent for the wait after its media connects; the bridge
/// stops it and starts it once more, with the same history on a fresh peer,
/// and that voice speaks.
#[tokio::test(start_paused = true)]
async fn a_silent_live_voice_is_started_once_more_and_then_speaks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, speaks) = voice(None);
    let (first, _silent) = voice(Some(spare));
    // Read only once the fresh peer's media connects.
    speaks.try_send([7; 320]).unwrap();
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let opened = Instant::now();
        loop {
            if let (_, Some(frame)) = call.next().await?.into_parts() {
                return Ok::<_, crate::Error>((frame, Instant::now() - opened));
            }
        }
    };
    let remote = async {
        let (_, start) = answer_then_start(&mut server).await;
        let (stop, retry) = stop_then_start(&mut server).await;
        (start, stop, retry)
    };
    let (result, (start, stop, retry)) = tokio::join!(client, remote);
    assert_eq!(result.unwrap(), ([7; 320], VOICE_WAIT));
    assert_eq!(stop["method"], "thread/realtime/stop");
    assert_eq!(stop["params"], json!({"threadId":"thread-1"}));
    assert_eq!(retry["method"], "thread/realtime/start");
    assert_eq!(retry["params"]["initialItems"], start["params"]["initialItems"]);
    assert_eq!(start["params"]["transport"]["sdp"], "fixture-offer");
    assert_eq!(retry["params"]["transport"]["sdp"], "retry-offer");
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_retry", null]),
            json!(["call.realtime_start_sent", "voice_retry"]),
            json!(["call.answer_received", null]),
            json!(["call.answer_applied", null]),
        ]
    );
}

/// A voice silent again after its retry is not retried twice: the call stays
/// up, silent, for the run's response wait to end it (`no_response`).
#[tokio::test(start_paused = true)]
async fn a_voice_silent_after_its_retry_is_left_to_the_response_wait() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, _still) = voice(None);
    let (first, _silent) = voice(Some(spare));
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let end = Instant::now() + Duration::from_secs(60);
        while let Ok(event) = timeout_at(end, call.next()).await {
            assert!(event?.into_parts().1.is_none());
        }
        Ok::<_, crate::Error>(())
    };
    let remote = async {
        answer_then_start(&mut server).await;
        stop_then_start(&mut server).await;
        // Nothing more is asked of the app server while the call stays up.
        timeout(Duration::from_secs(50), read(&mut server)).await.is_err()
    };
    let (result, quiet) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert!(quiet);
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_retry", null]),
            json!(["call.realtime_start_sent", "voice_retry"]),
            json!(["call.answer_received", null]),
            json!(["call.answer_applied", null]),
            json!(["call.voice_silent", "retry"]),
        ]
    );
}

/// The fake app server: stop the silent voice, then accept its new start.
async fn stop_then_start(server: &mut Server) -> (Value, Value) {
    let stop = read(server).await;
    write(server, json!({"id":stop["id"],"result":{}})).await;
    notification(server, "thread/realtime/closed", json!({"threadId":"thread-1"})).await;
    let retry = read(server).await;
    write(server, json!({"id":retry["id"],"result":{}})).await;
    let sdp = json!({"threadId":"thread-1","sdp":"retry-answer"});
    notification(server, "thread/realtime/sdp", sdp).await;
    (stop, retry)
}

/// The trace's voice events from the first applied answer: name and `after`.
fn voice_rows(path: &std::path::Path) -> Vec<Value> {
    let written = std::fs::read_to_string(path).unwrap();
    let rows: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"].as_str().is_some_and(|event| event.starts_with("call.")))
        .map(|row| json!([row["event"], row["after"]]))
        .collect();
    let applied = rows.iter().position(|row| row[0] == "call.answer_applied").unwrap();
    rows[applied..].to_vec()
}
