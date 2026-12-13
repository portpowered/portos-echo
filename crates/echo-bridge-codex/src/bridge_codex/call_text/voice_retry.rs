//! A Live text start's voice that stays silent is asked to speak the answer.
//!
//! Measured on the Echo: the voice started with the agent's answer in its
//! history often never takes its turn (dev.70 to dev.75: most runs after a
//! tool-heavy agent turn), and the run ends `no_response`. Its uplink is
//! steady (`call.voice_uplink`), its data channel shows only
//! `session.started`, and a voice started afresh stays silent just as often
//! (dev.71 to dev.75). In good runs the first reply audio comes 1.4 to 2.5 s
//! after the data channel opens. So when neither audio nor a voice event
//! follows within [`VOICE_WAIT`] of the media connecting, the bridge asks the
//! same voice to speak the answer, as plain sentences
//! (`thread/realtime/appendSpeech`): on dev.76 a silent voice spoke about
//! 2.5 s after that request, in both runs of the first pair. A second silence
//! is left to the run's response wait, which the answer sets to
//! [`VOICE_OWED`], and the answer goes on the screen (`take_unspoken`).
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

/// PROBE: how often, and how long at most, the data channel is polled for `session.started`.
const POLL: Duration = Duration::from_millis(50);
const POLL_MAX: Duration = Duration::from_secs(3);
/// The voice's wait for sound before it is asked to speak. On dev.71 a 15 s
/// wait only held the user in silence: after a long agent turn the voice
/// made no sound at all until it was retried. Each
/// attempt's first sound is traced (`call.voice_first_audio`), also one after
/// this wait lapsed.
pub(in crate::bridge_codex) const VOICE_WAIT: Duration = Duration::from_secs(6);

/// Room for the voice, once asked, to start speaking: on dev.76 it spoke
/// about 2.5 s after the request.
pub(in crate::bridge_codex) const RETRY_WINDOW: Duration = Duration::from_secs(20);

/// How long the voice has, from its answer, to start speaking: its wait, the
/// retry's window and 5 s of slack. The
/// run's response wait counts from the answer by this much
/// (`Event::TurnCompleted::voice_owed`), not from the text.
pub(in crate::bridge_codex) const VOICE_OWED: Duration =
    Duration::from_secs(VOICE_WAIT.as_secs() + RETRY_WINDOW.as_secs() + 5);

impl AgentFirst {
    pub(in crate::bridge_codex) fn voice_due(&self) -> Option<Instant> {
        match (self.due, self.polling) {
            (Some(due), Some((_, poll))) => Some(due.min(poll)),
            (due, polling) => due.or(polling.map(|(_, poll)| poll)),
        }
    }

    /// The voice attempt now running: 2 once the voice was asked to speak.
    pub(super) fn attempt(&self) -> u8 {
        if self.retried { 2 } else { 1 }
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// Ask the live voice to speak the answer as plain sentences; its turn
    /// is awaited for [`RETRY_WINDOW`]. Without an answer there is nothing to
    /// speak. The request's reply is read with the call's events
    /// (`queue_request`); one that is refused or never comes keeps the call.
    fn speak_answer(&mut self) -> Result<(), Error> {
        let Some(plain) = self.agent_first.plain.clone() else {
            return self.voice_silent("no_answer");
        };
        let deadline = Instant::now() + RETRY_WINDOW;
        let params = json!({"threadId": self.thread, "text": plain});
        let sent = self
            .queue_request("thread/realtime/appendSpeech", &params, deadline)
            .is_ok();
        (self.agent_first.retried, self.agent_first.due) = (true, Some(deadline));
        let fields = json!({"wait_ms": wait_ms(), "plain_chars": plain.chars().count(), "sent": sent});
        self.note("call.voice_retry", fields)
    }

    /// PROBE: ask the voice to speak the answer as soon as its media connects.
    fn speak_at_connect(&mut self, started: bool, waited_ms: u64) -> Result<(), Error> {
        let Some(plain) = self.agent_first.plain.clone() else {
            return Ok(());
        };
        let speech = format!("{}{plain}", super::ANSWERED);
        let params = json!({"threadId": self.thread, "text": speech});
        let sent = self
            .queue_request("thread/realtime/appendSpeech", &params, Instant::now() + RETRY_WINDOW)
            .is_ok();
        self.note(
            "call.voice_asked",
            json!({"at": "session_started", "started": started, "waited_ms": waited_ms, "sent": sent, "plain_chars": plain.chars().count()}),
        )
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

    /// Arm the wait once the voice's media connects; ask the voice to speak,
    /// or give up once asked, when it lapses without the voice taking its turn.
    pub(in crate::bridge_codex) fn voice_check(&mut self) -> Result<(), Error> {
        if self.awaiting_session()? {
            return Ok(());
        }
        let connected = *self.peer.states().borrow() == PeerState::Connected;
        let first = &mut self.call.agent_first;
        if first.stage != Stage::Live || first.heard {
            return Ok(());
        }
        match first.due {
            None if connected => {
                first.due = Some(Instant::now() + VOICE_WAIT);
            }
            Some(due) if Instant::now() >= due => {
                first.due = None;
                if first.retried {
                    return self.call.voice_silent("retry");
                }
                self.note_voice_events();
                return self.call.speak_answer();
            }
            _ => {}
        }
        Ok(())
    }

    /// PROBE: once the media connects, poll the data channel every
    /// [`POLL`] for the voice's `session.started` (at most [`POLL_MAX`]),
    /// then ask it to speak the answer. True while still waiting.
    fn awaiting_session(&mut self) -> Result<bool, Error> {
        let connected = *self.peer.states().borrow() == PeerState::Connected;
        let first = &self.call.agent_first;
        if first.stage != Stage::Live || first.heard || first.asked_at_connect || first.plain.is_none() || !connected {
            return Ok(false);
        }
        let now = Instant::now();
        let since = first.polling.map_or(now, |(since, _)| since);
        let started = self.session_started();
        if !started && now < since + POLL_MAX {
            self.call.agent_first.polling = Some((since, now + POLL));
            return Ok(true);
        }
        let first = &mut self.call.agent_first;
        (first.polling, first.asked_at_connect) = (None, true);
        let waited_ms = u64::try_from(now.duration_since(since).as_millis()).unwrap_or(u64::MAX);
        self.call.speak_at_connect(started, waited_ms)?;
        Ok(false)
    }

    /// Take the data channel's events so far (kept for `voice_events`): has
    /// the voice's `session.started` come?
    fn session_started(&mut self) -> bool {
        let Some(events) = self.peer.events() else { return false };
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        while let std::task::Poll::Ready(Some(event)) = events.recv_event().as_mut().poll(&mut context) {
            self.call.agent_first.early.push(event);
        }
        self.call
            .agent_first
            .early
            .iter()
            .any(|event| event.contains("\"session.started\""))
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
        self.call.start_answer(Some(offer), "offer_renewed")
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
    /// comes after its wait lapsed.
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
