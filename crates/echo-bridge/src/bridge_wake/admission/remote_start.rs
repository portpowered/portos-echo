//! Command deadlines and one first text turn owned by a voice run. The endpoint opens the call with
//! that turn (`bridge_endpoint::remote_start::open`).
use crate::bridge_wake::WakeOrigin;
use echo_contracts::endpoint::{AssistantState, Reply, StartSession, StartSessionReply};
use std::{
    future::Future,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{
    sync::{oneshot, watch},
    time::{Duration, Instant},
};

/// How long a Port OS start with `initialText` may take to open the call and
/// append its text before the reply. Opening a call takes seconds; the Port OS
/// Device gateway waits 10 s from sending the command, so this leaves room for
/// the reply to reach it.
pub(crate) const TEXT_START_WINDOW: Duration = Duration::from_secs(8);
/// How long a mic-only start waits for the peer's correlated capture.
const MIC_START_WINDOW: Duration = Duration::from_millis(2500);

pub(crate) struct Start {
    pub(crate) payload: StartSession,
    pub(crate) received: Instant,
    lease: watch::Receiver<()>,
    reply: oneshot::Sender<Reply>,
    window: Option<Duration>,
    wake: Option<WakeStart>,
    pub(crate) owner: Option<super::RemoteEnd>,
}

pub(crate) struct WakeStart {
    pub(crate) origin: WakeOrigin,
    pub(crate) speak: bool,
    pub(crate) timer_settlement: Option<oneshot::Receiver<()>>,
}

impl WakeStart {
    pub(crate) fn state(wake: Option<&Self>) -> AssistantState {
        if wake.is_none_or(|wake| wake.speak) {
            AssistantState::Thinking
        } else {
            AssistantState::Listening
        }
    }
}

impl Start {
    pub(super) fn new(
        payload: StartSession,
        received: Instant,
        lease: watch::Receiver<()>,
        (window, wake): (Option<Duration>, Option<WakeStart>),
    ) -> (Self, oneshot::Receiver<Reply>) {
        let (reply, outcome) = oneshot::channel();
        (
            Self {
                payload,
                received,
                lease,
                reply,
                window,
                wake,
                owner: None,
            },
            outcome,
        )
    }

    pub(crate) fn reply_deadline(&self) -> Instant {
        self.received
            + self.window.unwrap_or(if self.payload.initial_text.is_some() {
                TEXT_START_WINDOW
            } else {
                MIC_START_WINDOW
            })
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.reply.is_closed() || self.lease.has_changed().is_err() || Instant::now() >= self.reply_deadline()
    }

    pub(crate) fn lease(&self) -> watch::Receiver<()> {
        self.lease.clone()
    }

    pub(crate) fn text_state(&self) -> AssistantState {
        WakeStart::state(self.wake.as_ref())
    }

    pub(crate) fn refuse(self, outcome: Reply) {
        let _ = self.reply.send(outcome);
    }

    pub(crate) fn admit(mut self, id: &str, remote_mic: bool) -> Run {
        let deadline = self.reply_deadline();
        let label = safe_reason(&self.payload.reason);
        let text = self.payload.initial_text.take();
        let typed = text.is_some();
        let reply = if typed {
            Some(self.reply)
        } else {
            let _ = self.reply.send(Reply::StartSession(StartSessionReply::admitted(
                id,
                AssistantState::Listening,
            )));
            None
        };
        Run {
            timer_settlement: self.wake.as_mut().and_then(|wake| wake.timer_settlement.take()),
            initial: Mutex::new(text.zip(reply).map(|(text, reply)| TextTurn {
                text,
                params: self.payload.context,
                reply,
                wake: self.wake,
            })),
            id: id.into(),
            deadline,
            lease: self.lease,
            label,
            followup: AtomicBool::new(typed && remote_mic && self.payload.listen),
            loop_listen: None,
            remote_mic,
            text: typed,
        }
    }
}

pub(crate) struct Run {
    timer_settlement: Option<oneshot::Receiver<()>>,
    initial: Mutex<Option<TextTurn>>,
    id: String,
    deadline: Instant,
    pub(crate) lease: watch::Receiver<()>,
    label: &'static str,
    followup: AtomicBool,
    loop_listen: Option<Duration>,
    remote_mic: bool,
    text: bool,
}

pub(crate) struct TextTurn {
    pub(crate) text: String,
    pub(crate) params: Option<serde_json::Map<String, serde_json::Value>>,
    pub(crate) reply: oneshot::Sender<Reply>,
    pub(crate) wake: Option<WakeStart>,
}

tokio::task_local! { static INITIAL: Run; }

impl Run {
    pub(crate) fn with_loop_listen(mut self, configured: Option<Duration>) -> Self {
        if self.text && self.remote_mic {
            self.loop_listen = configured;
        }
        self
    }

    pub(crate) async fn scope<T>(self, work: impl Future<Output = T>) -> (T, Option<oneshot::Receiver<()>>) {
        let mut scoped = std::pin::pin!(INITIAL.scope(self, crate::bridge_trace::remote_scope(work)));
        let result = scoped.as_mut().await;
        // Drop the pending text reply so Cron can settle a failed start.
        let settlement = scoped.as_mut().take_value().and_then(|run| run.timer_settlement);
        (result, settlement)
    }
}

/// The trace owns the marker, which [`Run::scope`] sets with `INITIAL`.
pub(crate) fn remote() -> bool {
    crate::bridge_trace::remote()
}

pub(crate) fn reason() -> Option<&'static str> {
    INITIAL.try_with(|run| run.label).ok()
}

/// The run began with Port OS text, not with the device's microphone.
pub(crate) fn text() -> bool {
    INITIAL.try_with(|run| run.text).unwrap_or(false)
}

/// A text start's run whose text was already appended.
#[cfg(test)]
pub(crate) fn text_fixture() -> Run {
    Run {
        timer_settlement: None,
        initial: Mutex::new(None),
        id: "fixture-session".into(),
        deadline: Instant::now(),
        lease: watch::channel(()).1,
        label: "requested",
        followup: AtomicBool::new(false),
        loop_listen: None,
        remote_mic: true,
        text: true,
    }
}

pub(crate) fn loop_listen() -> Option<Duration> {
    INITIAL.try_with(|run| run.loop_listen).ok().flatten()
}

pub(crate) fn take_followup() -> bool {
    INITIAL
        .try_with(|run| run.followup.swap(false, Ordering::Relaxed))
        .unwrap_or(false)
}

/// The run's opening text, framed for a resumed park, and whether the reply speaks it.
pub(crate) fn opening(resuming: bool) -> Option<(String, bool)> {
    INITIAL
        .try_with(|run| {
            let turn = run.initial.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            turn.as_ref().map(|turn| {
                (
                    crate::bridge_wake::park::opening_text(&turn.text, turn.params.as_ref(), resuming),
                    turn.wake.as_ref().is_none_or(|wake| wake.speak),
                )
            })
        })
        .ok()
        .flatten()
}

/// Take the run's opening text turn with the run's id and reply deadline, once.
pub(crate) fn take_initial() -> Option<(TextTurn, String, Instant)> {
    INITIAL
        .try_with(|run| {
            let mut turn = run.initial.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            turn.take().map(|turn| (turn, run.id.clone(), run.deadline))
        })
        .ok()
        .flatten()
}

pub(crate) fn close_failed_timer_reply() {
    let _ = INITIAL.try_with(|run| {
        if run.timer_settlement.is_some() {
            // Let Cron observe this failure while the voice owner closes the call.
            drop(
                run.initial
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .take(),
            );
        }
    });
}

fn safe_reason(reason: &str) -> &'static str {
    if reason.trim().is_empty() {
        "unspecified"
    } else {
        "requested"
    }
}
