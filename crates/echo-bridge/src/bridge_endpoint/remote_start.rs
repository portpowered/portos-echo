//! Command deadlines and one first text turn owned by a voice run.
use crate::{Error, bridge_wake::WakeOrigin};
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
    pub(crate) owner: Option<super::voice::RemoteEnd>,
}

pub(crate) struct WakeStart {
    pub(crate) origin: WakeOrigin,
    pub(crate) speak: bool,
    pub(crate) timer_settlement: Option<oneshot::Receiver<()>>,
}

impl WakeStart {
    fn state(wake: Option<&Self>) -> AssistantState {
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

struct TextTurn {
    text: String,
    params: Option<serde_json::Map<String, serde_json::Value>>,
    reply: oneshot::Sender<Reply>,
    wake: Option<WakeStart>,
}

tokio::task_local! { static INITIAL: Run; }

impl Run {
    pub(crate) fn with_loop_listen(mut self, configured: Option<Duration>) -> Self {
        if self.text && self.remote_mic {
            self.loop_listen = configured;
        }
        self
    }

    pub(crate) async fn scope<T>(self, work: impl Future<Output = T>) -> T {
        let mut scoped = std::pin::pin!(INITIAL.scope(self, crate::bridge_trace::remote_scope(work)));
        let result = scoped.as_mut().await;
        // Drop the run's pending text reply before waiting for its durable timer
        // decision. The scheduler still runs here, even if work failed.
        if let Some(settled) = scoped.as_mut().take_value().and_then(|run| run.timer_settlement) {
            let _ = settled.await;
        }
        result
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

pub(crate) async fn open<R, W, P>(
    call: &mut crate::bridge_codex::MediaCall<'_, R, W, P>,
    options: &crate::bridge_codex::Options<'_>,
    tools: Vec<echo_codex::DynamicTool>,
    deadline: Instant,
) -> Result<(), Error>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let resuming = super::voice::Voice::current().is_some_and(|voice| voice.park_opening());
    let opening = INITIAL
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
        .flatten();
    if let Some((text, speak)) = opening {
        if speak {
            call.open_with_text(&text);
        } else {
            call.open_with_context(&text);
        }
    } else if resuming {
        let summary = crate::bridge_wake::park::armed_summary();
        if !summary.is_empty() {
            call.open_with_context(&format!("Still armed:\n{summary}"));
        }
    }
    call.start(options, tools, deadline)
        .await
        .inspect_err(|_| close_failed_timer_reply())?;
    admit_text(call).await
}

fn close_failed_timer_reply() {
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

/// Acknowledge the opening text once the call has accepted it.
async fn admit_text<R, W, P>(call: &mut crate::bridge_codex::MediaCall<'_, R, W, P>) -> Result<(), Error>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: echo_media::MediaPeer,
{
    let initial = INITIAL
        .try_with(|run| {
            let mut turn = run.initial.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            turn.take().map(|turn| (turn, run.id.clone(), run.deadline))
        })
        .ok()
        .flatten();
    let Some((turn, id, deadline)) = initial else {
        if let Some(voice) = super::voice::Voice::current() {
            crate::bridge_wake::park::resume(&voice, AssistantState::Listening)?;
        }
        return Ok(());
    };
    if turn.reply.is_closed() || Instant::now() >= deadline {
        return Err(Error::Deadline);
    }
    call.text_turn_opened().await?;
    if turn.reply.is_closed() || Instant::now() >= deadline {
        return Err(Error::Deadline);
    }
    let voice = super::voice::Voice::current();
    let resuming = voice.as_ref().is_some_and(super::voice::Voice::park_opening);
    let state = WakeStart::state(turn.wake.as_ref());
    if let Some(voice) = &voice {
        crate::bridge_wake::park::resume(voice, state)?;
    }
    if let Some(wake) = turn.wake {
        call.trace_wake_started(wake.origin, resuming.then_some(id.as_str()))?;
    }
    turn.reply
        .send(Reply::StartSession(StartSessionReply::admitted(&id, state)))
        .map_err(|_| Error::Control)?;
    if let Some(voice) = voice {
        voice.remote_admitted(&id);
    }
    Ok(())
}

fn safe_reason(reason: &str) -> &'static str {
    if reason.trim().is_empty() {
        "unspecified"
    } else {
        "requested"
    }
}
