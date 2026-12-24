//! A wake on a Live (v3) voice: held until the voice's output is quiet, and
//! asked for once more when the voice stays silent.
//!
//! Measured on the Echo (dev.55, GPT-Live): the provider keeps sending reply
//! audio for about 600 ms after its `turn.done` (about 30 frames discarded
//! after each reply), while the local reply boundary can settle first. Every
//! loop tick delivered at that boundary went unanswered; every tick
//! delivered while the voice was quiet was spoken. So a wake waits until no
//! reply audio has arrived for [`OUTPUT_QUIET`]: the tail plus margin, and
//! far above the measured 89 ms gaps inside one reply.
//!
//! A delivered speaking wake whose voice then sends neither audio nor a
//! voice event within [`WAKE_REPLY_WAIT`] gets its speech request once more.
//! First audio took 1.4 to 2.2 s in good runs (`voice_retry`), so ten
//! seconds is about five times the slowest, and well inside the run's 60 s
//! response wait. A second silence is left to that wait.
//!
//! A delegated answer is owed the same way. Codex hands it back to a Live
//! voice as context with no speech request, and the voice may never speak it
//! (dev.57: a loop tick's "tell me the time" resolved in 1.8 s, then nothing
//! played and every later tick stayed queued). So when the voice answers a
//! speaking wake by delegating, the turn's answer reply is due
//! [`WAKE_REPLY_WAIT`] after the turn completes, then asked for once. A
//! delegation no wake waited on, such as a screen action, hands nothing back:
//! the voice already handled it.
//!
//! What the voice sent after each speaking wake is one numbers-only row
//! (`call.wake_heard`), written at the next speaking wake or as the call
//! closes: a wake answered silently has replies but no audible frames, one
//! never answered has neither (dev.60: tick 3's run ended with no reply row).
use super::{
    super::{Event, MediaCall},
    Call, Error,
};
use echo_bridge_world::bridge_pacing::QUIET;
use echo_config::LiveProtocol;
use serde_json::json;
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

/// How long the voice's output stays quiet before a wake enters.
pub(in crate::bridge_codex) const OUTPUT_QUIET: Duration = Duration::from_secs(1);
/// How long a delivered speaking wake waits for its reply before one re-request.
pub(in crate::bridge_codex) const WAKE_REPLY_WAIT: Duration = Duration::from_secs(10);
/// The speech asked for when a handed-back answer went unspoken.
const HANDED_BACK: &str = "The agent has finished the request the user just made. Speak its answer to the user      now as your reply, briefly; do not delegate the request again. The agent's answer: ";
/// Upper bounds of the received frames' peak levels counted per call
/// (`call.rx_levels`): WebRTC silence, the [`QUIET`] line, then speech.
const PEAK_BOUNDS: [u16; 6] = [0, QUIET, 256, 1024, 4096, u16::MAX];

#[derive(Default)]
pub(in crate::bridge_codex) struct LiveWake {
    /// When the voice's last reply frame arrived.
    last_audio: Option<Instant>,
    /// A delivered speaking wake's or handed-back answer's speech, when its
    /// reply is due, and which of the two it is (`call.wake_retry`).
    awaiting: Option<(String, Instant, &'static str)>,
    /// Until when an agent turn answers the last speaking wake, which the
    /// voice has sent no sound for: that wake's wait and its one re-request's.
    answering: Option<Instant>,
    /// The agent turn the voice started instead of speaking that wake.
    owed: Option<String>,
    /// Received frames by peak level ([`PEAK_BOUNDS`]), numbers only.
    peaks: [u32; PEAK_BOUNDS.len()],
    /// What the voice sent since the last speaking wake, and when it went.
    heard: Option<(Instant, Heard)>,
}

/// Counts of the voice's frames and events after one speaking wake.
#[derive(Default)]
struct Heard {
    frames: u32,
    audible: u32,
    first_audible_ms: Option<u64>,
    deltas: u32,
    replies: u32,
    chars: usize,
    turns_started: u32,
    turns_completed: u32,
    handoffs: u32,
}

impl LiveWake {
    /// One received frame: true when it holds more than WebRTC silence.
    pub(in crate::bridge_codex) fn frame(&mut self, frame: &echo_media::PcmFrame) -> bool {
        let peak = frame.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
        if let Some(bucket) = PEAK_BOUNDS.iter().position(|bound| peak <= *bound) {
            self.peaks[bucket] = self.peaks[bucket].saturating_add(1);
        }
        if let Some((spoken, heard)) = &mut self.heard {
            heard.frames = heard.frames.saturating_add(1);
            if peak > QUIET {
                heard.audible = heard.audible.saturating_add(1);
                heard
                    .first_audible_ms
                    .get_or_insert_with(|| millis(Instant::now() - *spoken));
            }
        }
        peak > QUIET
    }

    /// One of the voice's events after a speaking wake, counted.
    pub(in crate::bridge_codex) fn event(&mut self, event: &Event) {
        let Some((_, heard)) = &mut self.heard else { return };
        match event {
            Event::Transcript { role, done: false, .. } if role == "assistant" => heard.deltas += 1,
            Event::ReplyDone { text } => {
                heard.replies += 1;
                heard.chars += text.chars().count();
            }
            Event::TurnStarted { .. } => heard.turns_started += 1,
            Event::TurnCompleted { .. } => heard.turns_completed += 1,
            Event::ReplyHandoff(_) | Event::Tool { .. } => heard.handoffs += 1,
            _ => {}
        }
    }

    pub(in crate::bridge_codex) fn audio(&mut self, now: Instant) {
        self.last_audio = Some(now);
        self.answering = None;
    }

    /// Audio or a voice event: the voice answered.
    pub(in crate::bridge_codex) fn voiced(&mut self) {
        self.awaiting = None;
    }

    /// An agent turn started. When the voice delegated a speaking wake
    /// without a sound (its tool call comes first, so the wake's wait is
    /// already over), that turn's answer is owed back.
    pub(in crate::bridge_codex) fn delegated(&mut self, turn: &str) {
        if self.answering.take().is_some_and(|until| Instant::now() <= until) {
            self.owed = Some(turn.to_owned());
        }
    }

    /// Whether `turn`, now complete, answered a speaking wake; once.
    pub(in crate::bridge_codex) fn owed(&mut self, turn: &str) -> bool {
        self.owed.take_if(|owed| owed == turn).is_some()
    }

    pub(in crate::bridge_codex) fn due(&self) -> Option<Instant> {
        self.awaiting.as_ref().map(|(_, due, _)| *due)
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// A speaking wake went to the voice: its reply is now due.
    pub(super) fn wake_spoken(&mut self, speech: &str) {
        let wake = &mut self.agent_first.live_wake;
        wake.heard = Some((Instant::now(), Heard::default()));
        wake.awaiting = Some((speech.to_owned(), Instant::now() + WAKE_REPLY_WAIT, "wake"));
        wake.answering = Some(Instant::now() + WAKE_REPLY_WAIT * 2);
    }

    /// A delegated turn handed its final text back to a Live voice: the
    /// voice's reply with it is now due. A text start's own agent turn is
    /// spoken by the voice it starts (`agent_first`), not here.
    pub(in crate::bridge_codex) fn handback_owed(&mut self, answer: &str) {
        if self.protocol == LiveProtocol::Realtime || !self.agent_first.voice_owns_answers() {
            return;
        }
        let speech = format!("{HANDED_BACK}{}", super::agent_first::bounded(answer));
        self.agent_first.live_wake.awaiting = Some((speech, Instant::now() + WAKE_REPLY_WAIT, "handback"));
    }

    /// What the voice sent since the last speaking wake, once (`call.wake_heard`).
    pub(super) fn wake_heard(&mut self) -> Result<(), Error> {
        let Some((spoken, heard)) = self.agent_first.live_wake.heard.take() else {
            return Ok(());
        };
        let fields = json!({"ms":millis(Instant::now() - spoken), "frames":heard.frames, "audible_frames":heard.audible,
            "first_audible_ms":heard.first_audible_ms, "transcript_deltas":heard.deltas, "replies_done":heard.replies,
            "reply_chars":heard.chars, "turns_started":heard.turns_started, "turns_completed":heard.turns_completed,
            "handoffs":heard.handoffs});
        self.note_turn("call.wake_heard", fields)
    }

    /// The call's received frames by peak level, once, as it closes.
    pub(in crate::bridge_codex) fn rx_levels(&mut self) -> Result<(), Error> {
        self.wake_heard()?;
        let peaks = std::mem::take(&mut self.agent_first.live_wake.peaks);
        if peaks.iter().all(|count| *count == 0) {
            return Ok(());
        }
        self.note_turn("call.rx_levels", json!({"peak_upto":PEAK_BOUNDS, "frames":peaks}))
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> MediaCall<'_, R, W, P> {
    /// When a wake may enter a Live voice: once its output has been quiet
    /// for [`OUTPUT_QUIET`]. None when no wait remains or the call is not Live.
    pub(crate) fn wake_quiet(&self) -> Option<Instant> {
        match self.protocol() {
            LiveProtocol::Live | LiveProtocol::LiveApi => {}
            LiveProtocol::Realtime => return None,
        }
        let quiet = self.call.agent_first.live_wake.last_audio? + OUTPUT_QUIET;
        (quiet > Instant::now()).then_some(quiet)
    }

    /// Ask once more for a delivered wake's speech once its reply is overdue.
    pub(in crate::bridge_codex) fn wake_retry(&mut self) -> Result<(), Error> {
        let now = Instant::now();
        let Some((speech, _, kind)) = self
            .call
            .agent_first
            .live_wake
            .awaiting
            .take_if(|(_, due, _)| *due <= now)
        else {
            return Ok(());
        };
        let params = json!({"threadId":self.call.thread, "text":speech});
        let sent = self
            .call
            .queue_request("thread/realtime/appendSpeech", &params, now + WAKE_REPLY_WAIT)
            .is_ok();
        let wait_ms = millis(WAKE_REPLY_WAIT);
        self.call
            .note_turn("call.wake_retry", json!({"wait_ms":wait_ms, "sent":sent, "for":kind}))
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
