//! Timer fixtures for the wakes' own tests and echo-bridge's: a timer owner on a fixed clock and a
//! live remote call that runs loops. Each returns `None` where a test would fail its setup.
use super::{Timers, condition::Conditions};
use crate::{
    bridge_trace::Trace,
    bridge_wake::{
        CallInbox,
        admission::{ServeNotice, Voice},
    },
    bridge_world::{SessionPort, scope},
};
use echo_contracts::endpoint::AssistantState;
use echo_svc_cron::Limits;
use jiff::{Timestamp, tz::TimeZone};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::time::Instant;

/// The fixtures' wall time when a test names none.
pub const START: &str = "2026-12-07T06:50:00Z";

/// A timer owner in Europe/London whose clock reads `at` (RFC 3339) now.
#[must_use]
pub fn at(trace: &Trace, private: &Path, at: &str) -> Option<Timers> {
    let epoch = SystemTime::from(at.parse::<Timestamp>().ok()?);
    Some(Timers::open(
        private,
        trace,
        Limits::default(),
        TimeZone::get("Europe/London").ok()?,
        Some((epoch, Instant::now())),
        Duration::from_mins(30),
        Conditions::default(),
    ))
}

/// A timer owner at [`START`] whose store already holds one quiet voice timer, `w_1`.
pub async fn quiet(trace: &Trace, private: &Path) -> Option<Timers> {
    let timers = at(trace, private, START)?;
    let [timer, ..] = timers.client_tools();
    let args = json!({"label":"Tea", "in_seconds":60, "speak":false, "params":{"kind":"fixture"}});
    let output: Value = serde_json::from_str(&timer.tool_output(args.to_string()).await).ok()?;
    if output["id"] != "w_1" {
        return None;
    }
    drop(timers);
    at(trace, private, START)
}

/// A ready voice owner with one admitted remote call, that call's session and its inbox.
pub async fn live(trace: &Trace) -> Option<(Voice, SessionPort, CallInbox)> {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).ok()?;
    let id = voice.begin_remote(AssistantState::Listening).ok()?;
    voice.remote_admitted(&id);
    let port = scope(trace.world(), None, async {
        SessionPort::open(Instant::now(), Some(Duration::from_secs(12)))
    })
    .await
    .ok()?;
    let mut inbox = CallInbox::new(voice.live_wakes());
    inbox.bind_run(Some(port.token().clone()));
    Some((voice, port, inbox))
}

/// Run `test` in a live call with a timer owner at [`START`] whose presence and Cloud conditions
/// come from `conditions`, then return the loops it stopped as `(id, by)` from the trace.
pub(super) async fn run_with(
    conditions: impl FnOnce(&Path) -> Conditions,
    test: impl AsyncFnOnce(Trace, Timers, Voice, SessionPort, CallInbox),
) -> Option<Vec<(String, String)>> {
    let private = tempfile::tempdir().ok()?;
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").ok()?;
    trace.tool_run(Some("run-fixture")).ok()?;
    let mut timers = at(&trace, private.path(), START)?;
    Arc::get_mut(&mut timers.0)?.conditions = conditions(private.path());
    let (voice, port, inbox) = live(&trace).await?;
    timers.0.voice.set(voice.clone()).ok()?;
    test(trace.clone(), timers, voice, port, inbox).await;
    trace.finish().ok()?;
    let rows = std::fs::read_to_string(path).ok()?;
    let mut stops = Vec::new();
    for line in rows.lines() {
        let row: Value = serde_json::from_str(line).ok()?;
        if row["event"] == "loop.stopped" {
            stops.push((row["id"].as_str()?.into(), row["by"].as_str()?.into()));
        }
    }
    Some(stops)
}

/// [`run_with`] without presence or Cloud conditions.
pub async fn run(
    test: impl AsyncFnOnce(Trace, Timers, Voice, SessionPort, CallInbox),
) -> Option<Vec<(String, String)>> {
    run_with(|_| Conditions::default(), test).await
}

/// Claim what is due now for `voice`, and say how many were.
#[must_use]
pub fn poll(timers: &Timers, voice: &Voice) -> usize {
    timers.poll(voice).len()
}
