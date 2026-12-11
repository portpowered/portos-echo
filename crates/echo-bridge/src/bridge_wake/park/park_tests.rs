use super::{Timers, condition::Conditions, tests::fixture};
use crate::{
    bridge_endpoint::voice::Voice,
    bridge_trace::Trace,
    bridge_voice::ServeNotice,
    bridge_wake::{CallInbox, Via, WakeInbox, park::By},
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::{AssistantState, Reply};
use serde_json::{Value, json};
use std::{fs, sync::Arc, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, advance},
};

#[path = "presence_tests.rs"]
mod presence_tests;

struct Fixture {
    home: tempfile::TempDir,
    trace: Trace,
    timers: Timers,
    voice: Voice,
    id: String,
}

impl Fixture {
    async fn open() -> (Self, SessionPort) {
        Self::open_with(|_| {}).await
    }

    async fn open_with(configure: impl FnOnce(&mut super::State)) -> (Self, SessionPort) {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir(home.path().join("workspace")).unwrap();
        let trace = Trace::open(&home.path().join("trace"), "api_key").unwrap();
        trace.tool_run(Some("run-1")).unwrap();
        let mut timers = fixture(&trace, home.path());
        let state = Arc::get_mut(&mut timers.0).unwrap();
        configure(state);
        state.conditions = Conditions {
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
async fn idle_without_watch_releases_the_run() {
    let (fixture, run) = Fixture::open().await;
    let mut terminal = fixture.voice.terminal();
    fixture.park(run);
    assert!(!fixture.voice.has_park());
    fixture.voice.close_finished();
    terminal.try_recv().unwrap();
    assert!(terminal.try_recv().is_err());
    assert_eq!(fixture.rows("session.parked").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn fired_watch_opens_call_in_same_session() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 10).await;
    fixture.park(run);
    advance(Duration::from_secs(10)).await;
    fixture.timers.poll(&fixture.voice);
    let (wake, owner) = fixture.timers.take_parked_wake().unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(fixture.voice.clone(), receiver, Some(&fixture.trace));
    let reply = inbox.post_scoped(wake, &owner);
    let opening = async {
        let start = fixture.voice.next_start().await;
        let text = super::super::park::opening_text(
            start.payload.initial_text.as_ref().unwrap(),
            start.payload.context.as_ref(),
            true,
        );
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
async fn concurrent_watch_results_share_one_reopened_call() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "First", 10).await;
    fixture.watch(&run, "Second", 10).await;
    fixture.park(run);
    advance(Duration::from_secs(10)).await;
    fixture.timers.poll(&fixture.voice);
    assert_eq!(fixture.rows("watch.fired").len(), 2);

    let deliveries = fixture.timers.run(&fixture.voice);
    tokio::pin!(deliveries);
    assert!(futures_util::poll!(deliveries.as_mut()).is_pending());
    let start = fixture.voice.next_start().await;
    let owner = start.owner.as_ref().unwrap();
    let id = fixture.voice.claim_park(Some(owner), By::Wake).unwrap();
    assert_eq!(id, fixture.id);
    assert!(start.payload.initial_text.as_ref().unwrap().contains("watch \"First\""));
    assert_eq!(
        start.payload.context.as_ref().unwrap()["fired"],
        json!({"timedOut":true})
    );
    assert!(futures_util::poll!(deliveries.as_mut()).is_pending());
    assert!(futures_util::poll!(std::pin::pin!(fixture.voice.next_start())).is_pending());

    fixture.trace.tool_run(Some("run-2")).unwrap();
    fixture.voice.resumed(AssistantState::Thinking).unwrap();
    start.refuse(Reply::StartSession(
        echo_contracts::endpoint::StartSessionReply::admitted(&id, AssistantState::Thinking),
    ));
    // The timer owner can process the start receipt while the live call is still opening its run.
    assert!(futures_util::poll!(deliveries.as_mut()).is_pending());
    assert_eq!(
        fixture.rows("wake.dropped"),
        Vec::<Value>::new(),
        "second watch before bind"
    );
    assert!(futures_util::poll!(std::pin::pin!(fixture.voice.next_start())).is_pending());

    let mut call = CallInbox::new(fixture.voice.live_wakes());
    call.bind(true);
    fixture.voice.wake_queue_bound();
    assert!(futures_util::poll!(deliveries.as_mut()).is_pending());
    let pending = call.take().unwrap();
    assert!(pending.wake.text.contains("watch \"Second\""));
    assert_eq!(
        json!(pending.wake.params),
        json!({"job":"synthetic","fired":{"timedOut":true}})
    );
    assert!(call.take().is_none());
    assert!(futures_util::poll!(std::pin::pin!(fixture.voice.next_start())).is_pending());
    let rows = fixture.rows("session.unparked");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session_id"], fixture.id);
    assert_eq!(rows[0]["run_id"], "run-2");
}

#[tokio::test(start_paused = true)]
async fn scoped_watch_is_refused_if_resumed_call_fails_before_bind() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 10).await;
    fixture.park(run);
    advance(Duration::from_secs(10)).await;
    fixture.timers.poll(&fixture.voice);
    let (wake, owner) = fixture.timers.take_parked_wake().unwrap();
    assert_eq!(
        fixture.voice.claim_park(None, By::WakeWord).as_deref(),
        Some(fixture.id.as_str())
    );
    fixture.voice.resumed(AssistantState::Listening).unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(fixture.voice.clone(), receiver, Some(&fixture.trace));
    let reply = inbox.post_scoped(wake, &owner);
    tokio::pin!(reply);
    assert!(futures_util::poll!(reply.as_mut()).is_pending());

    fixture.voice.remote_failed();
    assert_eq!(reply.await.unwrap_err(), crate::bridge_wake::WakeRefused::NotReady);
    assert_eq!(fixture.rows("wake.dropped")[0]["reason"], "not_ready");
    assert_eq!(fixture.rows("wake.delivered").len(), 0);
    assert!(futures_util::poll!(std::pin::pin!(fixture.voice.next_start())).is_pending());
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
async fn configured_cap_retires_a_watch_before_its_timeout() {
    let (mut fixture, run) = Fixture::open().await;
    let cap = Duration::from_mins(1);
    Arc::get_mut(&mut fixture.timers.0).unwrap().park_max = cap;
    fixture.watch(&run, "Marker", 120).await;
    fixture.park(run);
    advance(cap).await;
    let owner = fixture.voice.park_expired().await;
    fixture.voice.finish_park_cap(&owner);
    assert_eq!(fixture.listed().await.len(), 0);
    advance(cap).await;
    fixture.timers.poll(&fixture.voice);
    assert_eq!(fixture.rows("watch.fired").len(), 0);
    assert_eq!(fixture.rows("session.ended")[0]["reason"], "park_cap");
}

#[tokio::test(start_paused = true)]
async fn final_refused_watch_ends_without_a_delivered_start() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "First", 10).await;
    fixture.watch(&run, "Second", 20).await;
    fixture.park(run);
    fixture.voice.seed_mute(true);
    let first_deadline = fixture.trace.world().parked_until();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(fixture.voice.clone(), receiver, Some(&fixture.trace));
    for remaining in [1, 0] {
        advance(Duration::from_secs(10)).await;
        fixture.timers.poll(&fixture.voice);
        let (wake, owner) = fixture.timers.take_parked_wake().unwrap();
        assert_eq!(
            inbox.post_scoped(wake, &owner).await.unwrap_err(),
            crate::bridge_wake::WakeRefused::Muted
        );
        fixture.timers.watch_delivered(&owner);
        fixture.timers.finish_empty_park(&fixture.voice);
        assert_eq!(fixture.listed().await.len(), remaining);
        assert_eq!(
            fixture.trace.world().parked_until(),
            if remaining == 1 { first_deadline } else { None }
        );
    }
    assert_eq!(fixture.rows("session.ended").len(), 1);
    assert_eq!(fixture.rows("wake.delivered").len(), 0);
}

#[tokio::test(start_paused = true)]
async fn failed_resume_releases_the_claim_at_the_original_cap() {
    let (fixture, run) = Fixture::open().await;
    fixture.watch(&run, "Marker", 300).await;
    fixture.park(run);
    let owner = fixture.voice.park_scope().unwrap();
    let until = fixture.trace.world().parked_until().unwrap();
    assert_eq!(
        fixture.voice.claim_park(Some(&owner), By::Wake).as_deref(),
        Some(fixture.id.as_str())
    );
    assert!(fixture.voice.claim_park(Some(&owner), By::Wake).is_none());
    advance(Duration::from_secs(1)).await;
    fixture.voice.reopen_failed();
    assert_eq!(fixture.trace.world().parked_until(), Some(until));
    assert!(fixture.trace.world().run_token().is_none());
    assert_eq!(fixture.rows("session.unparked").len(), 0);
    assert_eq!(fixture.listed().await.len(), 1);
    assert_eq!(
        fixture.voice.claim_park(Some(&owner), By::WakeWord).as_deref(),
        Some(fixture.id.as_str())
    );
}

#[tokio::test(start_paused = true)]
async fn explicit_end_while_parked_cancels_all() {
    for screen in [false, true] {
        assert_explicit_end(screen).await;
    }
}

async fn assert_explicit_end(screen: bool) {
    let (fixture, run) = Fixture::open().await;
    let mut terminal = fixture.voice.terminal();
    fixture.watch(&run, "Marker", 300).await;
    fixture.watch(&run, "Other", 300).await;
    fixture
        .tool("set_timer", json!({"label":"Tea","in_seconds":600}), None)
        .await;
    fixture.park(run);
    let owner = fixture.voice.park_scope().unwrap();
    if screen {
        cancel_from_screen(&fixture);
    } else {
        for _ in 0..2 {
            assert_eq!(fixture.voice.end(&fixture.id, Instant::now()).await.code(), "OK");
        }
    }
    assert!(fixture.voice.claim_park(Some(&owner), By::Wake).is_none());
    terminal.try_recv().unwrap();
    assert!(terminal.try_recv().is_err());
    assert_park_ended(&fixture).await;
}

async fn assert_park_ended(fixture: &Fixture) {
    let rows = fixture.rows("session.ended");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["session_id"], fixture.id);
    assert_eq!(rows[0]["reason"], "explicit_end");
    let wakes = fixture.listed().await;
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0]["label"], "Tea");
}

fn cancel_from_screen(fixture: &Fixture) {
    let waiting = fixture.timers.screen_waiting().unwrap();
    assert_eq!(waiting.label, "Waiting: Marker");
    assert_eq!(
        fixture.voice.claim_park(None, By::WakeWord).as_deref(),
        Some(fixture.id.as_str())
    );
    assert!(!fixture.timers.stop_from_screen(&waiting.id));
    fixture.voice.reopen_failed();
    assert!(fixture.timers.stop_from_screen(&waiting.id));
    assert!(!fixture.timers.stop_from_screen(&waiting.id));
    assert!(fixture.timers.screen_waiting().is_none());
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
