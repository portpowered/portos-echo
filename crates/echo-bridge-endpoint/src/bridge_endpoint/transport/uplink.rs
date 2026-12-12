use super::Transport;
use crate::bridge_endpoint::{
    commands::{self, Prepared},
    snapshot::CAPTURE_WINDOW,
};
use portos_device::{Delivery, Outbox};
use reqwest::StatusCode;
use tokio::time::{Instant, sleep_until};

impl Transport {
    pub(super) async fn send_reply(&self, outbox: &Outbox<'_>, reply: Prepared<Option<Vec<u8>>>, deadline: Instant) {
        match reply {
            Prepared::Reply(body) => {
                outbox.send(body, deadline).await;
            }
            Prepared::Speaker { body, code } => self.send_speaker_ack(outbox, body, code, deadline).await,
            Prepared::Snapshot {
                body,
                timeout,
                busy,
                fence,
                received,
            } => {
                let expires = received + CAPTURE_WINDOW;
                let sent = tokio::select! {
                    biased;
                    () = fence.invalidated() => None,
                    sent = outbox.send(body, expires) => Some(sent),
                };
                match sent {
                    Some(true) => commands::audit(self.trace.as_ref(), "get-snapshot", "OK", received),
                    Some(false) => {
                        sleep_until(expires).await;
                        commands::audit(self.trace.as_ref(), "get-snapshot", "TIMEOUT", received);
                        outbox.send(timeout, deadline).await;
                    }
                    None => {
                        commands::audit(self.trace.as_ref(), "get-snapshot", "CAMERA_BUSY", received);
                        outbox.send(busy, deadline).await;
                    }
                }
            }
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
