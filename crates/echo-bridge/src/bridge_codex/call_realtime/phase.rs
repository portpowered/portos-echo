//! A retained call's uplink and server events per phase, for the trace: a
//! run, or the wait before it. A wake on a live call that the server never
//! hears shows here as a run whose frames left (`rtp_packets`) without a
//! speech start, or a wait whose speech start the server never ended
//! (`speaking`). A v3 call counts no server events, only its uplink.
use super::Realtime;
use crate::bridge_codex::{Error, MediaCall};
use echo_media::MediaPeer;
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::Instant,
};

/// Distinct server event types counted per phase; later types count as `other`.
const TYPES: usize = 32;
/// No frame was uplinked in the phase yet.
const NO_FRAME: u64 = u64::MAX;

pub(super) struct Phase {
    started: Instant,
    /// The peer's cumulative RTP packets when the phase began.
    packets: u64,
    frames: AtomicU32,
    first_frame_ms: AtomicU64,
    events: BTreeMap<String, u32>,
    /// The server's last speech report was a start it has not yet ended.
    speaking: bool,
}

impl Default for Phase {
    fn default() -> Self {
        Self::new(Instant::now(), 0, false)
    }
}

impl Phase {
    fn new(started: Instant, packets: u64, speaking: bool) -> Self {
        Self {
            started,
            packets,
            frames: AtomicU32::new(0),
            first_frame_ms: AtomicU64::new(NO_FRAME),
            events: BTreeMap::new(),
            speaking,
        }
    }

    /// The peer accepted one uplink frame at `now`.
    pub(super) fn uplinked(&self, now: Instant) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        let ms = u64::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(NO_FRAME - 1);
        let _ = self
            .first_frame_ms
            .compare_exchange(NO_FRAME, ms, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// One server event of type `kind`.
    pub(super) fn event(&mut self, kind: &str) {
        match kind {
            "input_audio_buffer.speech_started" => self.speaking = true,
            "input_audio_buffer.speech_stopped" => self.speaking = false,
            _ => {}
        }
        let kind = if self.events.len() < TYPES || self.events.contains_key(kind) {
            kind
        } else {
            "other"
        };
        let count = self.events.entry(kind.to_owned()).or_default();
        *count = count.saturating_add(1);
    }

    /// End the phase called `name` at `now`, with the peer's cumulative RTP
    /// packets, and begin the next: the phase's trace fields.
    fn close(&mut self, name: &str, packets: u64, now: Instant) -> serde_json::Value {
        let first = self.first_frame_ms.load(Ordering::Relaxed);
        let fields = serde_json::json!({
            "phase": name,
            "ms": u64::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(u64::MAX),
            "frames": self.frames.load(Ordering::Relaxed),
            "first_frame_ms": (first != NO_FRAME).then_some(first),
            "rtp_packets": packets.saturating_sub(self.packets),
            "events": self.events,
            "speaking": self.speaking,
        });
        *self = Self::new(now, packets, self.speaking);
        fields
    }
}

impl Realtime {
    /// The call accepted one uplink frame.
    pub(in crate::bridge_codex) fn uplinked(&self) {
        self.phase.uplinked(Instant::now());
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// A run opens (`open`) or closes on the call: trace the phase it ends,
    /// the wait before the run or the run itself, as `call.uplink`.
    /// # Errors
    /// The trace write failed.
    pub(crate) fn mark_run(&mut self, open: bool) -> Result<(), Error> {
        let name = if open { "wait" } else { "run" };
        let fields = self
            .realtime
            .phase
            .close(name, self.peer.sent_packets(), Instant::now());
        if let Some(trace) = &mut self.trace {
            trace.record("call.uplink", None, fields)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// T1: each phase reports its own uplink and server events, and a
    /// speech start the server never ended stays reported into the next.
    #[tokio::test(start_paused = true)]
    async fn a_phase_reports_its_uplink_events_and_an_unended_speech_start() {
        let mut phase = Phase::default();
        phase.event("input_audio_buffer.speech_started");
        phase.event("input_audio_buffer.speech_started");
        tokio::time::advance(Duration::from_millis(40)).await;
        let wait = phase.close("wait", 7, Instant::now());
        assert_eq!(wait["events"]["input_audio_buffer.speech_started"], 2);
        assert_eq!((wait["ms"].as_u64(), wait["rtp_packets"].as_u64()), (Some(40), Some(7)));
        assert!(wait["first_frame_ms"].is_null() && wait["speaking"] == true);
        tokio::time::advance(Duration::from_millis(30)).await;
        phase.uplinked(Instant::now());
        phase.uplinked(Instant::now());
        for kind in 0..=TYPES {
            phase.event(&kind.to_string());
        }
        let run = phase.close("run", 10, Instant::now());
        assert_eq!(
            (run["frames"].as_u64(), run["first_frame_ms"].as_u64()),
            (Some(2), Some(30))
        );
        assert_eq!(
            (run["rtp_packets"].as_u64(), run["speaking"].as_bool()),
            (Some(3), Some(true))
        );
        assert_eq!(
            (run["events"]["other"].as_u64(), run["events"]["0"].as_u64()),
            (Some(1), Some(1))
        );
    }
}
