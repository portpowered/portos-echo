use super::{Timers, condition::Conditions, tests::fixture};
use crate::{
    bridge_endpoint::voice::Voice,
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
    bridge_wake::{Via, WakeInbox, park::By},
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::{AssistantState, Reply};
use serde_json::{Value, json};
use std::{fs, sync::Arc, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, advance},
};

struct Fixture {
    home: tempfile::TempDir,
    trace: Trace,
    timers: Timers,
    voice: Voice,
    id: String,
}

impl Fixture {
    async fn open() -> (Self, SessionPort) {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("workspace")).unwrap();
        let trace = Trace::open(&home.path().join("trace"), "api_key").unwrap();
        trace.tool_run(Some("run-1")).unwrap();
        let mut timers = fixture(&trace, home.path());
        Arc::get_mut(&mut timers.0).unwrap().conditions = Conditions {
            home: Some(home.path().into()),
            ..Conditions::default()
        };
        let voice = Voice::default();
        timers.0.voice.set(voice.clone()).ok().unwrap();
        voice.observe(&ServeNotice::Ready).unwrap();
        let id = voice.begin_remote(AssistantState::Listening).unwrap();
        voice.remote_admitted(&id);
        let run = scope(trace.world(), None, async {
            SessionPort::open(Instant::now(), Some(Duration::from_secs(60)))
        })
        .await
        .unwrap();
        (
            Self {
                home,
                trace,
                timers,
                voice,
                id,
            },
            run,
        )
    }

    async fn tool(&self, name: &str, args: Value, run: Option<&SessionPort>) -> Value {
        self.timers
            .runner_tool(name, &args, run.map(SessionPort::token))
            .await
            .unwrap()
            .unwrap()
            .content
    }

    async fn watch(&self, run: &SessionPort, label: &str, timeout: u32) {
        let result = self
            .tool(
                "watch",
                json!({"label":label,"on":{"source":"file","path":"ready.txt","change":"created"},
            "prompt":"Marker observed", "timeout_seconds":timeout, "params":{"job":"synthetic"}}),
                Some(run),
            )
            .await;
        assert_eq!(
            (result["label"].as_str(), result["state"].as_str()),
            (Some(label), Some("armed"))
        );
    }

    fn park(&self, run: SessionPort) {
        self.timers.request_park(&run);
        drop(run);
        self.timers.commit_park();
    }

    fn rows(&self, event: &str) -> Vec<Value> {
        fs::read_to_string(self.home.path().join("trace"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .collect()
    }

    async fn listed(&self) -> Vec<Value> {
        self.tool("list_wakes", json!({}), None).await["wakes"]
            .as_array()
            .unwrap()
            .clone()
    }
}

#[tokio::test(start_paused = true)]
async fn idle_with_watch_parks_not_ends() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 300).await;
    fixture.timers.request_park(&run);
    assert!(!fixture.voice.park_waiting());
    drop(run);
    assert_eq!(fixture.trace.world().run_token(), None);
    fixture.timers.commit_park();
    assert!(fixture.voice.park_waiting());
    assert_eq!(fixture.rows("session.ended").len(), 0);
    let rows = fixture.rows("session.parked");
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0]["session_id"], &rows[0]["watches"]),
        (&json!(fixture.id), &json!(1))
    );
    assert_eq!(fixture.listed().await[0]["label"], "Marker");
}

#[tokio::test(start_paused = true)]
async fn fired_watch_opens_call_in_same_session() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 10).await;
    fixture.park(run);
    advance(Duration::from_secs(10)).await;
    fixture.timers.poll(&fixture.voice);
    let [(wake, owner)] = fixture.timers.take_parked_wakes().try_into().ok().unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(fixture.voice.clone(), receiver, Some(&fixture.trace));
    let reply = inbox.post_scoped(wake, &owner);
    let opening = async {
        let start = fixture.voice.next_start().await;
        let text = start.payload.initial_text.as_ref().unwrap();
        assert!(text.lines().any(|line| line == "Marker observed"));
        assert!(text.contains("\"timedOut\": true"));
        let owner = start.owner.as_ref().unwrap();
        let id = fixture.voice.claim_park(Some(owner), By::Wake).unwrap();
        assert_eq!(id, fixture.id);
        fixture.trace.tool_run(Some("run-2")).unwrap();
        fixture.voice.resumed(AssistantState::Thinking).unwrap();
        start.refuse(Reply::StartSession(
            echo_contracts::endpoint::StartSessionReply::admitted(&id, AssistantState::Thinking),
        ));
    };
    let (delivered, ()) = tokio::join!(reply, opening);
    let delivered = delivered.unwrap();
    assert_eq!(
        (delivered.session_id.as_str(), delivered.via),
        (fixture.id.as_str(), Via::Start)
    );
    assert_eq!(fixture.rows("session.unparked")[0]["run_id"], "run-2");
}

#[tokio::test(start_paused = true)]
async fn wake_word_while_parked_lists_armed() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Build\nmarker", 300).await;
    fixture
        .tool("set_timer", json!({"label":"Tea","in_seconds":480}), None)
        .await;
    fixture.park(run);
    assert_eq!(
        fixture.voice.claim_park(None, By::WakeWord).as_deref(),
        Some(fixture.id.as_str())
    );
    assert_eq!(fixture.timers.armed_summary(), "watch: Build marker\ntimer: Tea");
    fixture.trace.tool_run(Some("run-2")).unwrap();
    fixture.voice.resumed(AssistantState::Listening).unwrap();
    assert_eq!(fixture.rows("session.unparked")[0]["by"], "wake_word");
}

#[tokio::test(start_paused = true)]
async fn park_cap_ends_session_and_watches() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 7200).await;
    fixture.park(run);
    let expiry = fixture.voice.park_expired();
    tokio::pin!(expiry);
    advance(Duration::from_secs(7199)).await;
    assert!(futures_util::poll!(&mut expiry).is_pending());
    assert_eq!(fixture.rows("session.ended").len(), 0);
    advance(Duration::from_secs(1)).await;
    fixture.voice.finish_park_cap(&expiry.await);
    let rows = fixture.rows("session.ended");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["reason"], "park_cap");
    assert_eq!(fixture.listed().await.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn explicit_end_while_parked_cancels_all() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 300).await;
    fixture.watch(&run, "Other", 300).await;
    fixture
        .tool("set_timer", json!({"label":"Tea","in_seconds":600}), None)
        .await;
    fixture.park(run);
    let owner = fixture.voice.park_scope().unwrap();
    for _ in 0..2 {
        assert_eq!(fixture.voice.end(&fixture.id, Instant::now()).await.code(), "OK");
    }
    assert!(fixture.voice.claim_park(Some(&owner), By::Wake).is_none());
    assert_eq!(fixture.rows("session.ended").len(), 1);
    let wakes = fixture.listed().await;
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0]["label"], "Tea");
}

#[tokio::test(start_paused = true)]
async fn loop_never_parks() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 300).await;
    let hold = Instant::now() + Duration::from_secs(30);
    let world = fixture.trace.world();
    let session = world.loop_session(run.token()).unwrap();
    assert!(world.set_loop_hold(session, Some(hold)));
    fixture.timers.request_park(&run);
    advance(Duration::from_secs(29)).await;
    assert_eq!(world.loop_session(run.token()), Some(session));
    assert_eq!(fixture.rows("session.parked").len(), 0);
    advance(Duration::from_secs(1)).await;
    assert!(world.set_loop_hold(session, None));
    fixture.park(run);
    assert_eq!(fixture.rows("session.parked").len(), 1);
}
