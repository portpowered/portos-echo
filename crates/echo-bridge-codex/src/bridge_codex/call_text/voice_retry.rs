//! A Live text start's voice is asked to speak the agent's answer as soon as
//! its media connects.
//!
//! Measured on the Echo: a voice started with the agent's answer in its
//! history often never took its turn (dev.70 to dev.75: most runs after a
//! tool-heavy agent turn), and its run ended `no_response`, with a steady
//! uplink (`call.voice_uplink`) and only `session.started` on its data
//! channel. Asked to speak by `thread/realtime/appendSpeech`, a silent voice
//! spoke about 2.5 s later (dev.76, three of three). So the voice starts with
//! the text closing its history and no answer in it, and is asked to speak
//! the agent-done instruction and the plain answer the moment its media
//! connects: one path, with no wait for the voice to choose to speak first.
//! On dev.79 it spoke 0.9 to 1.7 s after that request, 2.3 to 3.4 s after the
//! answer, in five of five runs with no second reply. The request carries the
//! instruction because the plain answer alone, with the text dropped too, was
//! appended and not spoken (dev.78). A voice still silent [`VOICE_WAIT`]
//! after it was asked is asked once more, the same way, since a second ask
//! rescued every mute voice on dev.76. One still silent after that is left
//! to the run's response wait, which the answer sets to [`VOICE_OWED`], and
//! the answer goes on the screen (`take_unspoken`).
use super::{
    super::super::{Call, Event, MediaCall, MediaEvent},
    AgentFirst, Stage,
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

/// The voice's wait for its first sound once asked to speak: about four
/// times the slowest measured (1.7 s, dev.79). Its first sound is traced
/// (`call.voice_first_audio`), also one after this wait lapsed.
pub(in crate::bridge_codex) const VOICE_WAIT: Duration = Duration::from_secs(6);

/// How many times a silent voice is asked to speak.
const ASKS: u32 = 2;

/// How long the voice has, from its answer, to start speaking: the wait
/// after each ask and 5 s of slack. The run's response wait counts from the
/// answer by this much (`Event::TurnCompleted::voice_owed`), not from the text.
pub(in crate::bridge_codex) const VOICE_OWED: Duration =
    VOICE_WAIT.saturating_mul(ASKS).saturating_add(Duration::from_secs(5));

impl AgentFirst {
    pub(in crate::bridge_codex) fn voice_due(&self) -> Option<Instant> {
        self.due
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Ask the connected voice to speak the agent's answer, and give it
    /// [`VOICE_WAIT`] to start. The request's reply is read with the call's
    /// events (`queue_request`); one that is refused or never comes keeps the
    /// call.
    fn ask_to_speak(&mut self) -> Result<(), Error> {
        self.agent_first.asks += 1;
        let Some(speech) = self.agent_first.speech.clone() else {
            return Ok(());
        };
        let deadline = Instant::now() + VOICE_WAIT;
        let params = json!({"threadId": self.thread, "text": speech});
        let sent = self
            .queue_request("thread/realtime/appendSpeech", &params, deadline)
            .is_ok();
        self.agent_first.due = Some(deadline);
        let attempt = self.agent_first.asks;
        let fields = json!({"attempt": attempt, "wait_ms": wait_ms(), "chars": speech.chars().count(), "sent": sent});
        self.note("call.voice_asked", fields)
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

    /// Ask the voice to speak once its media connects, and once more when it
    /// is still silent at the end of its wait; then give up.
    pub(in crate::bridge_codex) fn voice_check(&mut self) -> Result<(), Error> {
        let connected = *self.peer.states().borrow() == PeerState::Connected;
        let first = &mut self.call.agent_first;
        if first.stage != Stage::Live || first.heard {
            return Ok(());
        }
        match first.due {
            None if connected && first.asks == 0 => return self.call.ask_to_speak(),
            Some(due) if Instant::now() >= due => {
                first.due = None;
                let again = first.asks < ASKS && first.speech.is_some();
                self.note_voice_events();
                return if again {
                    self.call.ask_to_speak()
                } else {
                    self.call.voice_silent("asked")
                };
            }
            _ => {}
        }
        Ok(())
    }

    /// A held offer gone stale in the agent turn (`OFFER_FRESH`) is made
    /// afresh on a new peer before the voice starts.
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

    /// Put the fresh peer in place of the stale one and start the voice on it.
    pub(in crate::bridge_codex) fn renewed(
        &mut self,
        renewed: Result<(P, String), echo_media::Error>,
    ) -> Result<(), Error> {
        let (peer, offer) = match renewed {
            Ok(renewed) => renewed,
            Err(error) => {
                self.call.note("call.offer_failed", json!({"cause": error.name()}))?;
                return Err(Error::Unavailable);
            }
        };
        // Dropping the stale peer releases it.
        drop(std::mem::replace(&mut self.peer, peer));
        self.realtime.rewire(self.camera_media());
        self.call.start_answer(Some(offer), "offer_renewed")
    }

    /// The next deadline: the realtime events', the asked voice's wait or a
    /// delivered wake's (`live_wake`).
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
            self.realtime.sounded(Instant::now());
            self.first_audio();
            self.voiced();
        }
    }

    /// Trace the voice's first sound after the answer, also one that comes
    /// after its wait lapsed.
    fn first_audio(&mut self) {
        let first = &mut self.call.agent_first;
        let Some(answered) = first.answered.filter(|_| !first.audio_noted) else {
            return;
        };
        first.audio_noted = true;
        let ms = u64::try_from(answered.elapsed().as_millis()).unwrap_or(u64::MAX);
        let fields = json!({"attempt": first.asks, "ms_after_answer": ms});
        if self.call.note("call.voice_first_audio", fields).is_err() {
            self.trace_failed.store(true, Ordering::Release);
        }
        self.note_voice_uplink();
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
