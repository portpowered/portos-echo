//! The bridge's clock: [`now`] and the anchor it reads live in echo-bridge-core's
//! `bridge_time`; this module measures the offset (`sntp`), at startup and then
//! every `clock.interval_seconds`, and traces each measurement.
//!
//! Each measurement appends `clock.offset` to the trace: `synced`, `hosts`
//! (the servers that agreed, or answered when unsynced), `servers` (configured)
//! and `corrected` (whether [`now`] differs from the system clock), with
//! `offset_ms` (network time minus system clock) when synced and a fixed
//! `reason` (`unreachable`, `disagreement`, `timeout`) when not. A run of
//! unsynced measurements is traced once. No server name or address is traced.
//! A failed measurement keeps the last good one and never fails the bridge.
pub mod clock_command;
pub(crate) mod sntp;
#[cfg(test)]
mod sntp_tests;
#[cfg(test)]
mod time_tests;
use crate::bridge_trace::Trace;
pub use echo_bridge_core::bridge_time::*;
use serde_json::json;
use sntp::Outcome;
use std::time::Duration;

const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);
/// Startup waits this long for the first measurement, so the first call has it.
const STARTUP: Duration = Duration::from_secs(4);
const RETRY: Duration = Duration::from_secs(60);

/// Stops the periodic measurement when dropped.
pub(crate) struct Watch(Option<tokio::task::JoinHandle<()>>);

impl Watch {
    pub(crate) async fn stop(mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

struct Reporter {
    trace: Option<Trace>,
    servers: usize,
    unsynced: bool,
}

impl Reporter {
    /// Adopt a good measurement, trace it, and say whether it was one.
    fn observe(&mut self, outcome: Outcome, startup: bool) -> bool {
        let fields = match outcome {
            Outcome::Synced { offset_ms, hosts } => {
                anchor(sntp::system_ms().saturating_add(offset_ms));
                self.unsynced = false;
                json!({"synced":true, "offset_ms":offset_ms, "hosts":hosts})
            }
            Outcome::Unsynced { .. } if self.unsynced => return false,
            Outcome::Unsynced { reason, answered } => {
                self.unsynced = true;
                json!({"synced":false, "reason":reason, "hosts":answered})
            }
        };
        let corrected = is_corrected();
        if let (Some(trace), serde_json::Value::Object(mut fields)) = (&mut self.trace, fields) {
            fields.insert("servers".into(), self.servers.into());
            fields.insert("corrected".into(), corrected.into());
            // The trace is evidence only: a full disk must not take the bridge down.
            if startup || !self.unsynced {
                let _ = trace.record("clock.offset", None, fields.into());
            } else {
                let _ = trace.buffer_clock_offset(fields.into());
            }
        }
        !self.unsynced
    }
}

/// Measure once, bounded, then keep measuring until the returned watch is dropped.
/// No servers: nothing is measured, traced or changed.
pub(crate) async fn start(servers: Vec<String>, interval: Duration, trace: Option<Trace>) -> Watch {
    if servers.is_empty() {
        return Watch(None);
    }
    let mut reporter = Reporter {
        trace,
        servers: servers.len(),
        unsynced: false,
    };
    let first = tokio::time::timeout(STARTUP, sntp::measure(&servers, QUERY_TIMEOUT))
        .await
        .unwrap_or(Outcome::Unsynced {
            reason: "timeout",
            answered: 0,
        });
    let mut synced = reporter.observe(first, true);
    Watch(Some(tokio::spawn(async move {
        loop {
            tokio::time::sleep(if synced { interval } else { RETRY.min(interval) }).await;
            synced = reporter.observe(sntp::measure(&servers, QUERY_TIMEOUT).await, false);
        }
    })))
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_WAKE_TIME: std::cell::Cell<std::time::SystemTime>;
}

/// The time a wake tells the model; a test pins it with `TEST_WAKE_TIME`.
pub(crate) fn wake_time() -> std::time::SystemTime {
    #[cfg(test)]
    if let Ok(now) = TEST_WAKE_TIME.try_with(std::cell::Cell::get) {
        return now;
    }
    now()
}

/// The quiet time snapshot a wake appends for the model (core's `utc::time_context`).
pub(crate) fn wake_time_context(zone: Option<&str>) -> Result<String, crate::Error> {
    let context = echo_bridge_core::utc::time_context("Wake-time", wake_time(), zone)?;
    Ok(format!(
        "{context}\nUse this newer time snapshot for time answers. This is quiet context. Do not read it aloud or reply to it."
    ))
}
