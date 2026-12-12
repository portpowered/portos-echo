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
use super::{super::MediaCall, Call, Error};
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

#[derive(Default)]
pub(in crate::bridge_codex) struct LiveWake {
    /// When the voice's last reply frame arrived.
    last_audio: Option<Instant>,
    /// A delivered speaking wake's speech and when its reply is due.
    awaiting: Option<(String, Instant)>,
}

impl LiveWake {
    pub(in crate::bridge_codex) fn audio(&mut self, now: Instant) {
        self.last_audio = Some(now);
    }

    /// Audio or a voice event: the voice answered.
    pub(in crate::bridge_codex) fn voiced(&mut self) {
        self.awaiting = None;
    }

    pub(in crate::bridge_codex) fn due(&self) -> Option<Instant> {
        self.awaiting.as_ref().map(|(_, due)| *due)
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Call<'_, R, W> {
    /// A speaking wake went to the voice: its reply is now due.
    pub(super) fn wake_spoken(&mut self, speech: &str) {
        self.agent_first.live_wake.awaiting = Some((speech.to_owned(), Instant::now() + WAKE_REPLY_WAIT));
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> MediaCall<'_, R, W, P> {
    /// When a wake may enter a Live voice: once its output has been quiet
    /// for [`OUTPUT_QUIET`]. None when no wait remains or the call is not Live.
    pub(crate) fn wake_quiet(&self) -> Option<Instant> {
        if self.protocol() != LiveProtocol::Live {
            return None;
        }
        let quiet = self.call.agent_first.live_wake.last_audio? + OUTPUT_QUIET;
        (quiet > Instant::now()).then_some(quiet)
    }

    /// Ask once more for a delivered wake's speech once its reply is overdue.
    pub(in crate::bridge_codex) fn wake_retry(&mut self) -> Result<(), Error> {
        let now = Instant::now();
        let Some((speech, _)) = self.call.agent_first.live_wake.awaiting.take_if(|(_, due)| *due <= now) else {
            return Ok(());
        };
        let params = json!({"threadId":self.call.thread, "text":speech});
        let sent = self
            .call
            .queue_request("thread/realtime/appendSpeech", &params, now + WAKE_REPLY_WAIT)
            .is_ok();
        let wait_ms = u64::try_from(WAKE_REPLY_WAIT.as_millis()).unwrap_or(u64::MAX);
        self.call
            .note_turn("call.wake_retry", json!({"wait_ms":wait_ms, "sent":sent}))
    }
}
