use super::Transport;
use crate::bridge_endpoint::commands::{self, Prepared, Snapshot};
use crate::bridge_trace::Trace;
use portos_device::{Delivery, Outbox};
use reqwest::StatusCode;
use std::time::Duration;
use tokio::time::Instant;

/// A snapshot's image upload ends this long before the command's reply
/// deadline (`command.deadline`, the gateway's 10 s `REPLY_WINDOW` from
/// arrival), so a failed upload still leaves time to deliver its `TIMEOUT`.
///
/// The capture keeps its board window (#779); the upload starts when the
/// capture ends and runs to `deadline - TIMEOUT_RESERVE`, about 8 s from
/// arrival: at least 2 s after a 6 s capture window and 5 s after a 3 s one.
/// On cronos (2026-12-23) a capture done at 3.2 s left the upload of a
/// 130 KB reply 2.8 s inside the old shared 6 s window; it missed it, and the
/// retry 20 s later answered in 2.7 s. Port OS itself waits 30 s.
pub(super) const TIMEOUT_RESERVE: Duration = Duration::from_secs(2);

/// Posts one uplink message: the link's `Outbox`, or a scripted uplink in tests.
trait Uplink {
    async fn deliver(&self, body: Option<Vec<u8>>, deadline: Instant) -> Delivery;
}

impl Uplink for Outbox<'_> {
    async fn deliver(&self, body: Option<Vec<u8>>, deadline: Instant) -> Delivery {
        Outbox::deliver(self, body, deadline).await
    }
}

impl Transport {
    pub(super) async fn send_reply(&self, outbox: &Outbox<'_>, reply: Prepared<Option<Vec<u8>>>, deadline: Instant) {
        match reply {
            Prepared::Reply(body) => {
                outbox.send(body, deadline).await;
            }
            Prepared::Speaker { body, code } => self.send_speaker_ack(outbox, body, code, deadline).await,
            Prepared::Snapshot(snapshot) => send_snapshot(outbox, self.trace.as_ref(), snapshot, deadline).await,
        }
    }

    /// Send one speaker ack. Port OS applies its state even when no caller
    /// waits any more (a fire-and-forget request, or one past its 60 s) and
    /// then answers 404: that ack is done, never retried.
    async fn send_speaker_ack(
        &self,
        outbox: &Outbox<'_>,
        body: Option<Vec<u8>>,
        code: &'static str,
        deadline: Instant,
    ) {
        let (outcome, http_status) = match outbox.deliver(body, deadline).await {
            Delivery::Answered => ("answered", None),
            Delivery::Unrouted => ("not_waiting", Some(StatusCode::NOT_FOUND.as_u16())),
            Delivery::Expired => ("expired", None),
            Delivery::Refused { status } => ("refused", Some(status)),
        };
        let fields = serde_json::json!({ "outcome": outcome, "code": code, "http_status": http_status });
        crate::bridge_endpoint::note(self.trace.as_ref(), "endpoint.speaker_ack", fields);
    }
}

/// Upload a captured snapshot by `deadline - TIMEOUT_RESERVE`, then answer
/// for it. A media fence that moves first answers `CAMERA_BUSY`; an upload
/// that expired or was refused answers `TIMEOUT` at once, by `deadline`. An
/// unrouted reply has no waiting caller, so nothing follows it. The delivery
/// is traced once as `endpoint.snapshot_reply`: sizes and times, never the image.
async fn send_snapshot(
    uplink: &impl Uplink,
    trace: Option<&Trace>,
    snapshot: Snapshot<Option<Vec<u8>>>,
    deadline: Instant,
) {
    let Snapshot {
        body,
        timeout,
        busy,
        fence,
        received,
    } = snapshot;
    let started = Instant::now();
    let upload_by = deadline.checked_sub(TIMEOUT_RESERVE).unwrap_or(deadline);
    let body_bytes = body.as_ref().map_or(0, Vec::len);
    let delivery = tokio::select! {
        biased;
        () = fence.invalidated() => None,
        delivery = uplink.deliver(body, upload_by) => Some(delivery),
    };
    let (outcome, http_status) = delivery.map_or(("fenced", None), traced);
    let fields = serde_json::json!({
        "outcome": outcome, "http_status": http_status, "body_bytes": body_bytes,
        "upload_ms": millis(started.elapsed()), "budget_ms": millis(upload_by.saturating_duration_since(started)),
    });
    crate::bridge_endpoint::note(trace, "endpoint.snapshot_reply", fields);
    let (code, answer) = match delivery {
        Some(Delivery::Answered | Delivery::Unrouted) => {
            commands::audit(trace, "get-snapshot", "OK", received);
            return;
        }
        Some(Delivery::Expired | Delivery::Refused { .. }) => ("TIMEOUT", timeout),
        None => ("CAMERA_BUSY", busy),
    };
    commands::audit(trace, "get-snapshot", code, received);
    uplink.deliver(answer, deadline).await;
}

/// A delivery's trace `outcome` and the HTTP status that decided it, where
/// known: `Answered` is any 2xx, which `portos-device` does not return.
fn traced(delivery: Delivery) -> (&'static str, Option<u16>) {
    match delivery {
        Delivery::Answered => ("answered", None),
        Delivery::Unrouted => ("unrouted", Some(StatusCode::NOT_FOUND.as_u16())),
        Delivery::Expired => ("expired", None),
        Delivery::Refused { status } => ("refused", Some(status)),
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "uplink_tests.rs"]
mod tests;
