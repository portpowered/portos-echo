use super::{PendingWake, Settlement, Wake, WakeMode, WakeOrigin, live::Receipt};
use crate::{
    bridge_trace::Trace,
    bridge_wake::admission::{RemoteEnd, SCREEN_START_WINDOW, Voice, remote_start::WakeStart},
};
use echo_contracts::endpoint::{Delivery, Reply, StartSession, WhenActive};
use serde_json::json;
use tokio::{
    sync::{oneshot, watch},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct WakeInbox {
    voice: Voice,
    lease: watch::Receiver<()>,
    trace: Option<Trace>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Delivered {
    pub session_id: String,
    pub via: Via,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Via {
    Inject,
    Start,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WakeRefused {
    Busy,
    Muted,
    Disabled,
    NotReady,
    NoSession,
    Other,
}

impl WakeInbox {
    #[must_use]
    pub fn new(voice: Voice, lease: watch::Receiver<()>, trace: Option<&Trace>) -> Self {
        Self {
            voice,
            lease,
            trace: trace.cloned(),
        }
    }

    /// # Errors
    /// No session takes the wake, or it was refused.
    pub async fn post(&self, wake: Wake) -> Result<Delivered, WakeRefused> {
        self.post_owned(PendingWake::new(wake, self.trace.clone(), None), None, None)
            .await
    }

    pub(super) async fn post_claimed(
        &self,
        wake: Wake,
        settled: oneshot::Receiver<()>,
    ) -> Result<Settlement, WakeRefused> {
        let (send, receive) = oneshot::channel();
        let receipt: Receipt = Box::new(move |_, outcome| {
            let _ = send.send(outcome);
        });
        let pending = PendingWake::new(wake, self.trace.clone(), Some(receipt));
        match self.post_owned(pending, None, Some(settled)).await?.via {
            Via::Start => Ok(Settlement::Delivered),
            Via::Inject => Ok(receive.await.unwrap_or(Settlement::Cancelled)),
        }
    }

    pub(super) async fn post_scoped(&self, wake: PendingWake, owner: &RemoteEnd) -> Result<Delivered, WakeRefused> {
        self.voice.wait_for_scoped_wake(owner).await;
        self.post_owned(wake, Some(owner.clone()), None).await
    }

    async fn post_owned(
        &self,
        wake: PendingWake,
        owner: Option<RemoteEnd>,
        timer_settlement: Option<oneshot::Receiver<()>>,
    ) -> Result<Delivered, WakeRefused> {
        let claimed = timer_settlement.is_some();
        let window = matches!(wake.wake.origin, WakeOrigin::Screen).then_some(SCREEN_START_WINDOW);
        let payload = StartSession {
            reason: "wake".into(),
            initial_text: None,
            listen: false,
            context: None,
            when_active: if window.is_some() {
                WhenActive::Refuse
            } else {
                WhenActive::Deliver
            },
        };
        let reply = self
            .submit(wake, payload, Instant::now(), window, (owner, timer_settlement))
            .await
            .ok_or(WakeRefused::NoSession)?;
        match reply {
            Reply::StartSession(reply) => Ok(Delivered {
                session_id: reply.session_id,
                via: match reply.delivery {
                    Delivery::Started => Via::Start,
                    Delivery::Delivered => Via::Inject,
                },
            }),
            refusal => Err(match refusal.code() {
                "BUSY" => WakeRefused::Busy,
                "MUTED" => WakeRefused::Muted,
                "DISABLED" => WakeRefused::Disabled,
                code if claimed && code != "NOT_READY" => WakeRefused::Other,
                _ => WakeRefused::NotReady,
            }),
        }
    }

    pub async fn portos(&self, mut payload: StartSession, received: Instant) -> Reply {
        let Some(text) = payload.initial_text.take() else {
            return Box::pin(self.voice.submit(payload, received, self.lease.clone(), (None, None))).await;
        };
        let wake = Wake {
            origin: WakeOrigin::Portos,
            text,
            params: payload.context.take(),
            speak: true,
            mode: WakeMode::InjectOrStart,
            loop_id: None,
        };
        self.submit(
            PendingWake::new(wake, self.trace.clone(), None),
            payload,
            received,
            None,
            (None, None),
        )
        .await
        .unwrap_or_else(crate::bridge_wake::admission::unavailable)
    }

    async fn submit(
        &self,
        mut pending: PendingWake,
        mut payload: StartSession,
        received: Instant,
        window: Option<Duration>,
        (owner, timer_settlement): (Option<RemoteEnd>, Option<oneshot::Receiver<()>>),
    ) -> Option<Reply> {
        if payload.when_active == WhenActive::Deliver {
            pending = match self.voice.inject_scoped(pending, None, owner.as_ref()) {
                Ok(reply) => return Some(reply),
                Err(pending) => *pending,
            };
        }
        if pending.wake.mode == WakeMode::InjectOnly && owner.is_none() {
            pending.record("wake.dropped", json!({"reason":"no_session"}));
            return None;
        }
        let scope = owner.or_else(|| self.voice.park_scope());
        let claimed = timer_settlement.is_some();
        payload.initial_text = Some(pending.wake.text.clone());
        payload.context.clone_from(&pending.wake.params);
        let started = WakeStart {
            origin: pending.wake.origin,
            speak: pending.wake.speak,
            timer_settlement,
        };
        let reply =
            Box::pin(
                self.voice
                    .submit_scoped(payload, received, self.lease.clone(), (window, Some(started)), scope),
            )
            .await;
        if !(matches!(reply, Reply::StartSession(_)) || claimed && reply.code() == "NOT_READY") {
            pending.record("wake.dropped", json!({"reason":reply.code().to_ascii_lowercase()}));
        }
        Some(reply)
    }
}
