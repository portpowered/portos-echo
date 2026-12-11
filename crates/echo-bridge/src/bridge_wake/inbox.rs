use super::{PendingWake, Wake, WakeMode, WakeOrigin, text::wake_text_with_summary};
use crate::{
    bridge_endpoint::remote_start::WakeStart,
    bridge_endpoint::voice::{RemoteEnd, SCREEN_START_WINDOW, Voice},
    bridge_trace::Trace,
};
use echo_contracts::endpoint::{Delivery, Reply, StartSession, WhenActive};
use serde_json::json;
use tokio::{
    sync::watch,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct WakeInbox {
    voice: Voice,
    lease: watch::Receiver<()>,
    trace: Option<Trace>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Delivered {
    pub session_id: String,
    pub via: Via,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Inject,
    Start,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WakeRefused {
    Busy,
    Muted,
    Disabled,
    NotReady,
    NoSession,
}

impl WakeInbox {
    pub(crate) fn new(voice: Voice, lease: watch::Receiver<()>, trace: Option<&Trace>) -> Self {
        Self {
            voice,
            lease,
            trace: trace.cloned(),
        }
    }

    pub(crate) async fn post(&self, wake: Wake) -> Result<Delivered, WakeRefused> {
        self.post_owned(PendingWake::new(wake, self.trace.clone(), None), None)
            .await
    }

    pub(super) async fn post_scoped(&self, wake: PendingWake, owner: &RemoteEnd) -> Result<Delivered, WakeRefused> {
        self.post_owned(wake, Some(owner.clone())).await
    }

    async fn post_owned(&self, wake: PendingWake, owner: Option<RemoteEnd>) -> Result<Delivered, WakeRefused> {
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
            .submit(wake, payload, Instant::now(), window, owner)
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
                _ => WakeRefused::NotReady,
            }),
        }
    }

    pub(crate) async fn portos(&self, mut payload: StartSession, received: Instant) -> Reply {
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
            None,
        )
        .await
        .unwrap_or_else(crate::bridge_endpoint::voice::unavailable)
    }

    async fn submit(
        &self,
        mut pending: PendingWake,
        mut payload: StartSession,
        received: Instant,
        window: Option<Duration>,
        owner: Option<RemoteEnd>,
    ) -> Option<Reply> {
        if payload.when_active == WhenActive::Deliver && owner.is_none() {
            pending = match self.voice.inject(pending) {
                Ok(reply) => return Some(reply),
                Err(pending) => *pending,
            };
        }
        if pending.wake.mode == WakeMode::InjectOnly && owner.is_none() {
            pending.record("wake.dropped", json!({"reason":"no_session"}));
            return None;
        }
        let scope = owner.or_else(|| self.voice.park_scope());
        let summary = if scope.is_some() {
            super::park::armed_summary()
        } else {
            String::new()
        };
        payload.initial_text = Some(wake_text_with_summary(&pending.wake, &summary));
        let started = WakeStart {
            origin: pending.wake.origin,
            speak: pending.wake.speak,
        };
        let reply =
            Box::pin(
                self.voice
                    .submit_scoped(payload, received, self.lease.clone(), (window, Some(started)), scope),
            )
            .await;
        if !matches!(reply, Reply::StartSession(_)) {
            pending.record("wake.dropped", json!({"reason":reply.code().to_ascii_lowercase()}));
        }
        Some(reply)
    }
}
