//! The parked episode spans call generations. Its handle cannot admit media.
use super::cron::Timers;
use crate::{bridge_trace::Trace, bridge_world::SessionPort};
use echo_core_api::SessionHandle;
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Closing,
    Waiting,
    Opening(By),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Wake,
    WakeWord,
}

#[derive(Clone)]
pub(crate) struct Episode {
    pub(crate) phase: Phase,
    pub(crate) handle: SessionHandle,
    pub(crate) trace: Trace,
    pub(crate) run: String,
    pub(crate) cap: Duration,
}

impl Episode {
    pub(crate) fn waiting(&self) -> bool {
        self.phase == Phase::Waiting
    }

    pub(crate) fn commit(&self, id: &str, watches: usize) {
        self.trace.world().park(self.handle, Instant::now() + self.cap);
        let _ = self.trace.clone().record(
            "session.parked",
            Some(&self.run),
            json!({"session_id":id,"watches":watches}),
        );
    }

    pub(crate) fn until(&self) -> Option<Instant> {
        self.trace.world().parked_until()
    }

    pub(crate) fn resumed(&self, id: &str, by: By) {
        self.trace.world().unpark(self.handle);
        let mut trace = self.trace.clone();
        let run = trace.current_run().ok().flatten();
        let by = match by {
            By::Wake => "wake",
            By::WakeWord => "wake_word",
        };
        let _ = trace.record("session.unparked", run.as_deref(), json!({"session_id":id,"by":by}));
    }

    pub(crate) fn end(&self, id: &str, reason: &str) {
        self.trace.world().unpark(self.handle);
        let _ = self.trace.clone().record(
            "session.ended",
            Some(&self.run),
            json!({"session_id":id,"reason":reason}),
        );
    }
}

pub(crate) fn request(port: &SessionPort) {
    if let Some(timers) = Timers::current() {
        timers.request_park(port);
    }
}

pub(crate) fn call_closed() {
    if let Some(timers) = Timers::current() {
        timers.commit_park();
    }
}

pub(crate) fn resume_failed() {
    if let Some(voice) = crate::bridge_wake::admission::Voice::current() {
        voice.reopen_failed();
    }
}

pub(crate) fn closing() -> bool {
    crate::bridge_wake::admission::Voice::current().is_some_and(|voice| voice.has_park())
}

pub(crate) fn armed_summary() -> String {
    Timers::current().map_or_else(String::new, |timers| timers.armed_summary())
}

pub(crate) fn opening_text(
    text: &str,
    params: Option<&serde_json::Map<String, serde_json::Value>>,
    resuming: bool,
) -> String {
    let summary = if resuming { armed_summary() } else { String::new() };
    super::text::opening_text(text, params, &summary)
}

pub(crate) fn resume(
    voice: &crate::bridge_wake::admission::Voice,
    state: echo_contracts::endpoint::AssistantState,
) -> Result<(), crate::Error> {
    let timers = Timers::current();
    if let Some((timers, owner)) = timers.as_ref().zip(voice.park_scope()) {
        timers.resume_watches(&owner);
    }
    voice.resumed(state)?;
    if let Some(timers) = timers {
        timers.refresh_presence_after_resume();
    }
    Ok(())
}
