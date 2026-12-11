use super::{Wake, WakeMode, WakeOrigin, wake_text};
use crate::{
    bridge_endpoint::voice::{SCREEN_START_WINDOW, Voice},
    bridge_trace::Trace,
};
use echo_contracts::endpoint::{Reply, StartSession, WhenActive};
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
        if wake.mode == WakeMode::InjectOnly {
            return Err(WakeRefused::NoSession);
        }
        let window = matches!(wake.origin, WakeOrigin::Screen).then_some(SCREEN_START_WINDOW);
        let payload = StartSession {
            reason: "wake".into(),
            initial_text: None,
            listen: false,
            context: None,
            when_active: WhenActive::Deliver,
        };
        let reply = self.submit(wake, payload, Instant::now(), window).await;
        match reply {
            Reply::StartSession(reply) => Ok(Delivered {
                session_id: reply.session_id,
                via: Via::Start,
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
            mode: WakeMode::InjectOrStart,
        };
        self.submit(wake, payload, received, None).await
    }

    async fn submit(
        &self,
        wake: Wake,
        mut payload: StartSession,
        received: Instant,
        window: Option<Duration>,
    ) -> Reply {
        let origin = wake.origin.name();
        if let Some(mut trace) = self.trace.clone() {
            let _ = trace.record("wake.received", None, json!({"origin":origin,"mode":"inject_or_start"}));
        }
        payload.initial_text = Some(wake_text(&wake));
        let reply = Box::pin(
            self.voice
                .submit(payload, received, self.lease.clone(), (window, Some(wake.origin))),
        )
        .await;
        if !matches!(reply, Reply::StartSession(_))
            && let Some(mut trace) = self.trace.clone()
        {
            let reason = reply.code().to_ascii_lowercase();
            let _ = trace.record("wake.dropped", None, json!({"origin":origin,"reason":reason}));
        }
        reply
    }
}
