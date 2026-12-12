use super::{
    tests::{entries, fixture, fixture_at, runner},
    *,
};
use crate::{bridge_voice::ServeNotice, bridge_wake::admission::unavailable};
use echo_contracts::endpoint::{AssistantState, Reply, StartSession, StartSessionReply, WhenActive};
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use tokio::time::advance;

struct TestTimer {
    timers: Timers,
    voice: Voice,
    inbox: WakeInbox,
    _lease: watch::Sender<()>,
    trace: Trace,
    private: tempfile::TempDir,
}

impl TestTimer {
    async fn armed() -> Self {
        let private = tempfile::tempdir().unwrap();
        let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
        let timers = fixture(&trace, private.path());
        let voice = Voice::default();
        voice.observe(&ServeNotice::Ready).unwrap();
        let (lease, receiver) = watch::channel(());
        let inbox = WakeInbox::new(voice.clone(), receiver, Some(&trace));
        assert_eq!(
            runner(
                &timers,
                "set_timer",
                &json!({"label":"Tea","in_seconds":1,"prompt":"Synthetic private wake marker"})
            )
            .await
            .content["id"],
            "w_1"
        );
        Self {
            timers,
            voice,
            inbox,
            _lease: lease,
            trace,
            private,
        }
    }

    fn saved(&self) -> PathBuf {
        self.private.path().join("cron/wakes.json")
    }

    fn rows(&self, event: &str) -> Vec<Value> {
        fs::read_to_string(self.private.path().join("trace"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|row| row["event"] == event)
            .collect()
    }

    fn empty(&self) {
        assert!(self.timers.poll(&self.voice).is_empty());
        assert!(self.voice.next_start().now_or_never().is_none());
    }

    fn claim(&self, attempt: u32) -> Claimed {
        let mut due = self.timers.poll(&self.voice);
        assert_eq!(due.len(), 1);
        let claim = due.pop().unwrap();
        assert_eq!((claim.due.id.0.as_str(), claim.attempt), ("w_1", attempt));
        let saved = entries(&self.saved());
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0]["id"], "w_1");
        assert_eq!(saved[0]["claim"]["attempt"], attempt);
        assert!(saved[0]["claim"]["since"].is_string());
        claim
    }

    fn break_store(&self) -> impl FnOnce() + use<> {
        let directory = self.private.path().join("cron");
        let backup = directory.with_extension("offline");
        let before = fs::read(self.saved()).unwrap();
        fs::rename(&directory, &backup).unwrap();
        fs::write(&directory, b"block directory creation").unwrap();
        move || {
            assert_eq!(fs::read(backup.join("wakes.json")).unwrap(), before);
            fs::remove_file(&directory).unwrap();
            fs::rename(backup, directory).unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn timer_retries_from_each_failure_and_drops_once_after_store_recovers() {
    let test = TestTimer::armed().await;
    advance(Duration::from_secs(1)).await;
    let restore = test.break_store();
    test.empty();
    restore();
    advance(Duration::from_secs(1)).await;
    for (attempt, interval) in [(1, 10), (2, 30), (3, 60), (4, 0)] {
        let claim = test.claim(attempt);
        let start = async {
            let start = test.voice.next_start().await;
            assert!(start.payload.initial_text.as_deref().unwrap().starts_with("[Wake w_1"));
            advance(Duration::from_secs(2)).await;
            let restore = (attempt == 4).then(|| test.break_store());
            start.refuse(unavailable());
            restore
        };
        let ((), restore) = tokio::join!(test.timers.deliver(&test.inbox, claim), start);
        if let Some(restore) = restore {
            assert_eq!(test.rows("wake.dropped"), Vec::<Value>::new());
            restore();
            advance(Duration::from_secs(1)).await;
            test.empty();
        } else {
            assert_eq!(
                test.timers.world().core_deadline(),
                Some(Instant::now() + Duration::from_secs(interval))
            );
            advance(Duration::from_secs(interval - 1)).await;
            test.empty();
            advance(Duration::from_secs(1)).await;
        }
    }
    advance(Duration::from_secs(120)).await;
    test.empty();
    assert_eq!(
        test.rows("wake.start_failed")
            .into_iter()
            .map(|row| json!([row["origin"], row["attempt"]]))
            .collect::<Vec<_>>(),
        (1..=4).map(|attempt| json!(["timer", attempt])).collect::<Vec<_>>()
    );
    let dropped = test.rows("wake.dropped");
    assert_eq!(dropped.len(), 1);
    assert_eq!(
        json!([dropped[0]["origin"], dropped[0]["reason"]]),
        json!(["timer", "start_failed"])
    );
    assert_eq!(test.rows("wake.delivered"), Vec::<Value>::new());
    assert_eq!(entries(&test.saved()), Vec::<Value>::new());
    let writes = test.rows("wake.store_failed");
    assert_eq!(writes.len(), 2);
    assert_eq!(
        json!([writes[0]["operation"], writes[1]["operation"]]),
        json!(["due", "settle"])
    );
}

#[tokio::test(start_paused = true)]
async fn in_flight_timer_restarts_once_within_grace_and_is_missed_at_cutoff() {
    for (restarted, late) in [("2026-12-07T06:55:00Z", false), ("2026-12-07T06:55:01Z", true)] {
        let mut test = TestTimer::armed().await;
        advance(Duration::from_secs(1)).await;
        let claim = test.claim(1);
        {
            let delivery = test.timers.deliver(&test.inbox, claim);
            tokio::pin!(delivery);
            assert!(futures_util::poll!(delivery.as_mut()).is_pending());
            drop(test.voice.next_start().now_or_never().unwrap());
        }
        test.timers = fixture_at(&test.trace, test.private.path(), restarted);
        if late {
            let rows = test.rows("wake.missed");
            assert_eq!(rows.len(), 1);
            assert_eq!(
                json!([rows[0]["id"], rows[0]["origin"], rows[0]["late_seconds"]]),
                json!(["w_1", "timer", 300])
            );
        } else {
            let claim = test.claim(2);
            let admit = async {
                let start = test.voice.next_start().await;
                assert!(start.payload.initial_text.as_deref().unwrap().starts_with("[Wake w_1"));
                start.refuse(Reply::StartSession(StartSessionReply::admitted(
                    "fixture-session",
                    AssistantState::Thinking,
                )));
            };
            tokio::join!(test.timers.deliver(&test.inbox, claim), admit);
            assert_eq!(test.rows("wake.missed"), Vec::<Value>::new());
        }
        test.empty();
        test.empty();
        assert_eq!(entries(&test.saved()), Vec::<Value>::new());
        assert_eq!(test.rows("wake.start_failed"), Vec::<Value>::new());
    }
}

#[tokio::test(start_paused = true)]
async fn cancelling_a_timer_retry_does_not_retry_a_failed_portos_wake() {
    let test = TestTimer::armed().await;
    advance(Duration::from_secs(1)).await;
    let claim = test.claim(1);
    let refuse = || async { test.voice.next_start().await.refuse(unavailable()) };
    let check_in_flight = async {
        let start = test.voice.next_start().await;
        let update = runner(&test.timers, "update_wake", &json!({"id":"w_1","prompt":"Updated"})).await;
        assert_eq!(update.content["reason"], "That wake is no longer armed.");
        start.refuse(unavailable());
    };
    tokio::join!(test.timers.deliver(&test.inbox, claim), check_in_flight);
    let alarm = entries(&test.saved());
    assert_eq!(alarm[0]["claim"], json!({"attempt":2}));
    let request = StartSession {
        reason: "fixture".into(),
        initial_text: Some("Synthetic text".into()),
        listen: false,
        context: None,
        when_active: WhenActive::Deliver,
    };
    let (reply, ()) = tokio::join!(test.inbox.portos(request, Instant::now()), refuse());
    assert_eq!(reply.code(), "NOT_READY");
    assert_eq!(entries(&test.saved()), alarm);
    let cancelled = runner(&test.timers, "cancel_wake", &json!({"id":"w_1"})).await;
    assert_eq!(cancelled.content, json!({"id":"w_1","cancelled":true}));
    advance(Duration::from_secs(120)).await;
    test.empty();
    assert_eq!(entries(&test.saved()), Vec::<Value>::new());
    assert_eq!(test.rows("wake.start_failed").len(), 1);
    let dropped = test.rows("wake.dropped");
    assert_eq!(dropped.len(), 1);
    assert_eq!(
        json!([dropped[0]["origin"], dropped[0]["reason"]]),
        json!(["portos", "not_ready"])
    );
}

#[tokio::test(start_paused = true)]
async fn a_denied_timer_wake_records_one_private_safe_drop() {
    let test = TestTimer::armed().await;
    test.voice.seed_mute(true);
    advance(Duration::from_secs(1)).await;
    test.timers.deliver(&test.inbox, test.claim(1)).await;
    advance(Duration::from_secs(120)).await;
    test.empty();
    assert_eq!(entries(&test.saved()), Vec::<Value>::new());
    assert_eq!(test.rows("wake.start_failed"), Vec::<Value>::new());
    let dropped = test.rows("wake.dropped");
    assert_eq!(dropped.len(), 1);
    assert_eq!(
        json!([dropped[0]["origin"], dropped[0]["reason"]]),
        json!(["timer", "muted"])
    );
    let trace = fs::read_to_string(test.private.path().join("trace")).unwrap();
    assert!(!trace.contains("Synthetic private wake marker"));
}
