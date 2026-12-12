//! A Live text start's voice that stays silent is started once more.
//!
//! Measured on the Echo (#591 follow-up): about one run in six, the voice
//! started with the agent's answer in its history never takes its turn, and
//! the run ends `no_response`. In good runs the first reply audio comes 1.4 to
//! 2.2 s after the data channel opens. After a 40 s agent turn the first
//! voice made no sound in 16 s (dev.71) while a retry spoke about 10 s after
//! its start (dev.70). So when neither audio nor a voice event
//! follows within [`VOICE_WAIT`] of the media connecting, the bridge stops that
//! voice and starts it once more on a fresh peer. The history is the same but
//! for the user's request, which the retry drops, and the answer, which it
//! gets as plain sentences to speak (`answer_only`): on dev.59 a retry with
//! identical items stayed silent too, and on dev.72 a retry that still had
//! the request stayed silent after a 47 s agent turn. A second
//! silence is left to the run's response wait, which the answer sets to
//! [`VOICE_OWED`] so the retry has its [`RETRY_WINDOW`]. Codex refuses a start
//! while a voice is active, so the start waits for the stop's closure.
use super::{
    super::super::{Call, Event, MediaCall, MediaEvent, rpc_error},
    AgentFirst, SPOKEN, Stage,
};
use crate::Error;
use echo_media::{MediaPeer, PeerState, Renewal, SetupObserver, SetupStage};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

/// The first voice's wait for sound before its retry. On dev.71 a 15 s wait
/// only held the user in silence: after a long agent turn the first voice
/// made no sound at all, and the voice that spoke was the retry. Each
/// attempt's first sound is traced (`call.voice_first_audio`), also one after
/// this wait lapsed.
pub(in crate::bridge_codex) const VOICE_WAIT: Duration = Duration::from_secs(6);

/// Room for the retried voice to start speaking: on dev.70 it spoke about
/// 10 s after its start.
pub(in crate::bridge_codex) const RETRY_WINDOW: Duration = Duration::from_secs(20);

/// How long the voice has, from its answer, to start speaking: the first
/// voice's wait, the retry's window and 5 s of slack for starting both. The
/// run's response wait counts from the answer by this much
/// (`Event::TurnCompleted::voice_owed`), not from the text.
pub(in crate::bridge_codex) const VOICE_OWED: Duration =
    Duration::from_secs(VOICE_WAIT.as_secs() + RETRY_WINDOW.as_secs() + 5);

/// The retry's items: the same items spoke nothing, so the retry drops the
/// user's request, which the voice might act on (search, delegate) instead of
/// speaking, and keeps only the answer, as plain sentences to speak. The first
/// voice keeps the request, so each mute run shows both what the first voice
/// did (`call.voice_events`) and whether an answer-only voice speaks.
fn answer_only(items: &mut Vec<serde_json::Value>, plain: &str) {
    items.retain(|item| item["role"] != "user");
    if let Some(answer) = items.last_mut() {
        answer["text"] = format!("{SPOKEN}{plain}").into();
    }
}

impl AgentFirst {
    pub(in crate::bridge_codex) fn voice_due(&self) -> Option<Instant> {
        self.due
    }

    /// The voice attempt now running: the retry once it is started.
    pub(super) fn attempt(&self) -> u8 {
        if self.retried && self.stage != Stage::Renewing {
            2
        } else {
            1
        }
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Stop the silent voice. It starts again once Codex reports it closed
    /// and the fresh peer's offer is in (`restart_voice`).
    fn stop_silent_voice(&mut self) -> Result<(), Error> {
        let params = json!({"threadId": self.thread});
        let id = self
            .io
            .begin_request("thread/realtime/stop", &params)
            .map_err(rpc_error)?;
        if let Some(old) = self.agent_first.pending.replace(id) {
            self.io.cancel(&old);
        }
        let first = &mut self.agent_first;
        (first.stage, first.retried, first.closed, first.offer) = (Stage::Renewing, true, false, None);
        let plain = self.agent_first.plain.as_ref().map(|plain| plain.chars().count());
        self.note("call.voice_retry", json!({"wait_ms": wait_ms(), "plain_chars": plain}))
    }

    /// Ask the live voice to speak the plain answer (`thread/realtime/appendSpeech`).
    fn speak_answer(&mut self) -> Result<(), Error> {
        let Some(plain) = self.agent_first.plain.clone() else {
            return self.voice_silent("no_answer");
        };
        let params = json!({"threadId": self.thread, "text": plain});
        let deadline = Instant::now() + RETRY_WINDOW;
        let sent = self
            .queue_request("thread/realtime/appendSpeech", &params, deadline)
            .is_ok();
        let first = &mut self.agent_first;
        (first.retried, first.due) = (true, Some(deadline));
        let chars = plain.chars().count();
        self.note(
            "call.voice_retry",
            json!({"wait_ms": wait_ms(), "plain_chars": chars, "via": "append_speech", "sent": sent}),
        )
    }

    /// Codex closed a voice: true when it is the one the retry stopped.
    pub(in crate::bridge_codex) fn voice_closed(&mut self) -> Result<bool, Error> {
        if self.agent_first.stage != Stage::Renewing || self.agent_first.closed {
            return Ok(false);
        }
        self.agent_first.closed = true;
        self.restart_voice()?;
        Ok(true)
    }

    fn restart_voice(&mut self) -> Result<(), Error> {
        let first = &mut self.agent_first;
        if first.stage != Stage::Renewing || !first.closed {
            return Ok(());
        }
        let Some(offer) = first.offer.take() else {
            return Ok(());
        };
        let items = first
            .last
            .as_mut()
            .and_then(|params| params["initialItems"].as_array_mut());
        if let (Some(items), Some(plain)) = (items, first.plain.as_deref()) {
            answer_only(items, plain);
        }
        self.start_voice(Some(offer), "voice_retry")
    }

    /// No voice spoke the answer: it goes on the screen instead (`take_unspoken`).
    fn voice_silent(&mut self, after: &str) -> Result<(), Error> {
        self.agent_first.heard = true;
        self.agent_first.unspoken = self.agent_first.plain.take();
        self.note("call.voice_silent", json!({"wait_ms": wait_ms(), "after": after}))
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// The agent-first answer, as plain sentences, once no voice spoke it: the
    /// call's screen shows it so the user still gets it (`A2ui::show_answer`).
    pub(in crate::bridge_codex) fn take_unspoken(&mut self) -> Option<String> {
        self.call.agent_first.unspoken.take()
    }

    /// Arm the wait once the voice's media connects; retry the voice, or give
    /// up after a retry, when it lapses without the voice taking its turn.
    pub(in crate::bridge_codex) fn voice_check(&mut self) -> Result<(), Error> {
        let connected = *self.peer.states().borrow() == PeerState::Connected;
        let first = &mut self.call.agent_first;
        if first.stage != Stage::Live || first.heard {
            return Ok(());
        }
        match first.due {
            None if connected => first.due = Some(Instant::now() + VOICE_WAIT),
            Some(due) if Instant::now() >= due => {
                first.due = None;
                if first.retried {
                    return self.call.voice_silent("retry");
                }
                self.note_voice_events();
                if self.call.agent_first.plain.is_some() {
                    return self.call.speak_answer();
                }
                let failed = self.trace_failed.clone();
                let observer = self.call.setup_trace.clone().map(|trace| setup_observer(trace, failed));
                let Some(renewal) = self.peer.renew(observer) else {
                    return self.call.voice_silent("no_renewal");
                };
                self.renewal = Some(renewal);
                return self.call.stop_silent_voice();
            }
            _ => {}
        }
        Ok(())
    }

    /// A held offer gone stale in the agent turn (`OFFER_FRESH`) is made
    /// afresh on a new peer before the voice starts, as a retry's is.
    pub(in crate::bridge_codex) fn renew_offer(&mut self) -> Result<(), Error> {
        if self.call.agent_first.stage != Stage::Offering || self.renewal.is_some() {
            return Ok(());
        }
        let failed = self.trace_failed.clone();
        let observer = self.call.setup_trace.clone().map(|trace| setup_observer(trace, failed));
        match self.peer.renew(observer) {
            Some(renewal) => self.renewal = Some(renewal),
            // A peer that cannot renew starts the voice on its own offer.
            None => self.call.start_answer(None, "agent_turn")?,
        }
        Ok(())
    }

    /// Put the fresh peer in place of the stale or silent voice's and offer it.
    pub(in crate::bridge_codex) fn renewed(
        &mut self,
        renewed: Result<(P, String), echo_media::Error>,
    ) -> Result<(), Error> {
        let offering = self.call.agent_first.stage == Stage::Offering;
        let (peer, offer) = match renewed {
            Ok(renewed) => renewed,
            Err(error) if offering => {
                self.call.note("call.offer_failed", json!({"cause": error.name()}))?;
                return Err(Error::Unavailable);
            }
            Err(_) => return self.call.voice_silent("renew_failed"),
        };
        // Dropping the stale or silent voice's peer releases it.
        drop(std::mem::replace(&mut self.peer, peer));
        if offering {
            return self.call.start_answer(Some(offer), "offer_renewed");
        }
        self.call.agent_first.offer = Some(offer);
        self.call.restart_voice()
    }

    /// The next of the realtime events', the voice retry's and a delivered
    /// wake's (`live_wake`) deadlines.
    pub(in crate::bridge_codex) fn wake_due(&self) -> Option<Instant> {
        [
            self.realtime.due(),
            self.call.agent_first.voice_due(),
            self.call.agent_first.live_wake.due(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Audio or a voice event shows the voice took its turn.
    pub(in crate::bridge_codex) fn heard(&mut self, event: &Result<MediaEvent, Error>) {
        let Ok(event) = event else { return };
        if event.audio.is_some() {
            return self.frame_heard(event.audio.as_ref());
        }
        if let Some(event) = event.control_event() {
            self.call.agent_first.live_wake.event(event);
        }
        let voiced = match event.control_event() {
            Some(Event::Transcript { role, .. }) => role == "assistant",
            Some(Event::ReplyDone { .. } | Event::Tool { .. } | Event::TurnStarted { .. } | Event::ReplyHandoff(_)) => {
                true
            }
            _ => false,
        };
        if voiced {
            self.voiced();
        }
    }

    /// One frame arrived. WebRTC keeps sending silent frames between replies
    /// and before a voice speaks, so only a frame with sound is the voice's
    /// output: for a wake (`live_wake`; dev.56: every loop tick stayed queued
    /// behind silence) and for its turn (`voice_check`; dev.57: a voice that
    /// sent only silence after a 33 s agent turn was never retried).
    pub(in crate::bridge_codex) fn frame_heard(&mut self, frame: Option<&echo_media::PcmFrame>) {
        let Some(frame) = frame else { return };
        if self.call.agent_first.live_wake.frame(frame) {
            self.call.agent_first.live_wake.audio(Instant::now());
            self.first_audio();
            self.voiced();
        }
    }

    /// Trace each voice attempt's first sound after the answer, also one that
    /// comes after its wait lapsed or from the voice the retry is stopping.
    fn first_audio(&mut self) {
        let first = &mut self.call.agent_first;
        let attempt = first.attempt();
        let Some(answered) = first.answered.filter(|_| attempt > first.audio_noted) else {
            return;
        };
        first.audio_noted = attempt;
        let ms = u64::try_from(answered.elapsed().as_millis()).unwrap_or(u64::MAX);
        let fields = json!({"attempt": attempt, "ms_after_answer": ms});
        if self.call.note("call.voice_first_audio", fields).is_err() {
            self.trace_failed.store(true, Ordering::Release);
        }
        self.note_voice_uplink(attempt);
    }

    fn voiced(&mut self) {
        self.call.agent_first.live_wake.voiced();
        self.started();
    }

    /// The voice took its turn (`voice_check`).
    fn started(&mut self) {
        let first = &mut self.call.agent_first;
        if first.stage == Stage::Live {
            (first.heard, first.due) = (true, None);
        }
    }
}

/// The renewed peer once it is ready; pending while there is none.
/// Cancellation-safe: the task is kept until it completes.
pub(in crate::bridge_codex) async fn renewal<P>(
    task: &mut Option<Renewal<P>>,
) -> Result<(P, String), echo_media::Error> {
    let Some(handle) = task.as_mut() else {
        return std::future::pending().await;
    };
    let result = handle.await.unwrap_or(Err(echo_media::Error::Closed));
    *task = None;
    result
}

/// Trace the peer's ICE and data channel setup; a failed write fails the call.
pub(in crate::bridge_codex) fn setup_observer(
    trace: crate::bridge_trace::Trace,
    failed: Arc<AtomicBool>,
) -> SetupObserver {
    Arc::new(move |stage| {
        let event = match stage {
            SetupStage::IceConnected => "call.ice_connected",
            SetupStage::DataChannelOpen => "call.data_channel_open",
        };
        trace.clone().record(event, None, json!({})).map_err(|_| {
            failed.store(true, Ordering::Release);
            echo_media::Error::Transport
        })
    })
}

fn wait_ms() -> u64 {
    u64::try_from(VOICE_WAIT.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "voice_retry_tests.rs"]
mod tests;
