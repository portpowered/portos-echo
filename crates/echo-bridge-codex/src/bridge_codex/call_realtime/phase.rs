//! A retained call's uplink and server events per phase, for the trace: a
//! run, or the wait before it. A wake on a live call that the server never
//! hears shows here as a run whose frames left (`rtp_packets`) without a
//! speech start, or a wait whose speech start the server never ended
//! (`speaking`). The level says whether the frames held sound, and the RTCP
//! view whether the server reported receiving them. A v3 call counts no
//! server events, only its uplink. While a v2 call waits between runs its
//! sender keeps the uplink alive with digital silence, which shows in the
//! wait's `rtp_packets`.
use super::Realtime;
use crate::bridge_codex::{Error, MediaCall};
use echo_config::LiveProtocol;
use echo_link::PcmFormat;
use echo_media::{MediaPeer, PcmFrame, UplinkReport};
use serde_json::{Value, json};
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
/// A 20 ms frame's summed squares at -50 and -40 dBFS RMS:
/// 320 * (32768 * 10^(dB/20))^2.
const ABOVE_50: u64 = 3_435_974;
const ABOVE_40: u64 = 34_359_738;

/// What the uplinked PCM held, before encoding.
#[derive(Default)]
struct Level {
    peak: AtomicU32,
    squares: AtomicU64,
    above_50: AtomicU32,
    above_40: AtomicU32,
}

impl Level {
    fn add(&self, frame: &PcmFrame) {
        let (mut peak, mut squares) = (0_u32, 0_u64);
        for sample in frame {
            let magnitude = u32::from(sample.unsigned_abs());
            peak = peak.max(magnitude);
            squares += u64::from(magnitude * magnitude);
        }
        self.peak.fetch_max(peak, Ordering::Relaxed);
        self.squares.fetch_add(squares, Ordering::Relaxed);
        self.above_50
            .fetch_add(u32::from(squares > ABOVE_50), Ordering::Relaxed);
        self.above_40
            .fetch_add(u32::from(squares > ABOVE_40), Ordering::Relaxed);
    }

    /// Peak and RMS in dBFS (floored at -120) over `frames` frames.
    fn fields(&self, frames: u32) -> Value {
        let dbfs = |amplitude: f64| ((200.0 * (amplitude / 32768.0).log10()).round() / 10.0).max(-120.0);
        let samples = u64::from(frames) * 320;
        let mean = self.squares.load(Ordering::Relaxed).checked_div(samples);
        let rms = mean.map(|mean| f64::from(u32::try_from(mean).unwrap_or(u32::MAX)).sqrt());
        json!({
            "peak_dbfs": (frames > 0).then(|| dbfs(f64::from(self.peak.load(Ordering::Relaxed)))),
            "rms_dbfs": rms.map(dbfs),
            "above_50": self.above_50.load(Ordering::Relaxed),
            "above_40": self.above_40.load(Ordering::Relaxed),
        })
    }
}

pub(super) struct Phase {
    started: Instant,
    /// The peer's cumulative RTP packets and statistics when the phase began.
    packets: u64,
    report: Option<UplinkReport>,
    frames: AtomicU32,
    first_frame_ms: AtomicU64,
    level: Level,
    /// The run's capture format, packed; 0 until its first chunk.
    format: AtomicU64,
    events: BTreeMap<String, u32>,
    /// The server's last speech report was a start it has not yet ended.
    speaking: bool,
}

impl Default for Phase {
    fn default() -> Self {
        Self::new(Instant::now(), (0, None), false)
    }
}

impl Phase {
    fn new(started: Instant, (packets, report): (u64, Option<UplinkReport>), speaking: bool) -> Self {
        Self {
            started,
            packets,
            report,
            frames: AtomicU32::new(0),
            first_frame_ms: AtomicU64::new(NO_FRAME),
            level: Level::default(),
            format: AtomicU64::new(0),
            events: BTreeMap::new(),
            speaking,
        }
    }

    /// The peer accepted one uplink frame at `now`.
    pub(super) fn uplinked(&self, frame: &PcmFrame, now: Instant) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.level.add(frame);
        let ms = u64::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(NO_FRAME - 1);
        let _ = self
            .first_frame_ms
            .compare_exchange(NO_FRAME, ms, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// The device's microphone chunks arrive in `format`.
    pub(super) fn captured(&self, format: PcmFormat) {
        let packed = (u64::from(format.rate) << 32) | (u64::from(format.width) << 16) | u64::from(format.channels);
        self.format.store(packed, Ordering::Relaxed);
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
    /// packets and statistics, and begin the next: the phase's trace fields.
    fn close(&mut self, name: &str, (packets, report): (u64, Option<UplinkReport>), now: Instant) -> Value {
        let first = self.first_frame_ms.load(Ordering::Relaxed);
        let frames = self.frames.load(Ordering::Relaxed);
        let format = self.format.load(Ordering::Relaxed);
        let fields = json!({
            "phase": name,
            "ms": u64::try_from(now.saturating_duration_since(self.started).as_millis()).unwrap_or(u64::MAX),
            "frames": frames,
            "first_frame_ms": (first != NO_FRAME).then_some(first),
            "level": self.level.fields(frames),
            "format": (format != 0).then(|| json!({"rate": format >> 32, "width": (format >> 16) & 0xFFFF,
                "channels": format & 0xFFFF})),
            "rtp_packets": packets.saturating_sub(self.packets),
            "rtcp": report.map(|report| rtcp(&report, &self.report.unwrap_or_default())),
            "events": self.events,
            "speaking": self.speaking,
        });
        *self = Self::new(now, (packets, report.or(self.report)), self.speaking);
        fields
    }
}

/// The connection's view of the phase: what it sent, and what the server's
/// RTCP receiver reports in the phase said it received.
fn rtcp(now: &UplinkReport, then: &UplinkReport) -> Value {
    json!({
        "sent": now.rtp_sent.saturating_sub(then.rtp_sent),
        "reports": now.reports.saturating_sub(then.reports),
        "remote_received": now.remote_highest.saturating_sub(then.remote_highest),
        "remote_lost": now.remote_lost.saturating_sub(then.remote_lost),
        "jitter_ms": (now.remote_jitter_ms * 10.0).round() / 10.0,
        "wire_sent": now.wire_sent.saturating_sub(then.wire_sent),
        "wire_received": now.wire_received.saturating_sub(then.wire_received),
    })
}

impl Realtime {
    /// The call accepted one uplink frame.
    pub(in crate::bridge_codex) fn uplinked(&self, frame: &PcmFrame) {
        let now = Instant::now();
        self.phase.uplinked(frame, now);
        if let Ok(mut pacing) = self.pacing.lock() {
            pacing.add(frame, now);
        }
    }

    /// The uplink's evenness since it was last taken, and start over.
    pub(in crate::bridge_codex) fn take_pacing(&self) -> serde_json::Value {
        self.pacing
            .lock()
            .map_or(serde_json::Value::Null, |mut pacing| pacing.take(Instant::now()))
    }

    /// The run's microphone chunks arrive in `format`.
    pub(in crate::bridge_codex) fn captured(&self, format: PcmFormat) {
        self.phase.captured(format);
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// A run opens (`open`) or closes on the call: trace the phase it ends,
    /// the wait before the run or the run itself, as `call.uplink`. A v2
    /// call's sender sends silence while it waits.
    /// # Errors
    /// The trace write failed.
    pub(crate) async fn mark_run(&mut self, open: bool) -> Result<(), Error> {
        match self.call.protocol {
            LiveProtocol::Realtime => self.peer.keep_alive(!open),
            // A Live API session without speech drops to its standby price by itself.
            LiveProtocol::Live | LiveProtocol::LiveApi => {}
        }
        let name = if open { "wait" } else { "run" };
        let counts = (self.peer.sent_packets(), self.peer.uplink_report().await);
        let fields = self.realtime.phase.close(name, counts, Instant::now());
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
        let wait = phase.close("wait", (7, None), Instant::now());
        assert_eq!(wait["events"]["input_audio_buffer.speech_started"], 2);
        assert_eq!((wait["ms"].as_u64(), wait["rtp_packets"].as_u64()), (Some(40), Some(7)));
        assert!(wait["first_frame_ms"].is_null() && wait["speaking"] == true);
        assert!(wait["level"]["peak_dbfs"].is_null() && wait["rtcp"].is_null() && wait["format"].is_null());
        tokio::time::advance(Duration::from_millis(30)).await;
        phase.uplinked(&[0; 320], Instant::now());
        phase.uplinked(&[0; 320], Instant::now());
        for kind in 0..=TYPES {
            phase.event(&kind.to_string());
        }
        let run = phase.close("run", (10, None), Instant::now());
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

    /// T1: the level is the uplinked PCM's, the format the run's capture, and
    /// the RTCP view the change in the connection's statistics over the phase.
    #[tokio::test(start_paused = true)]
    async fn a_phase_reports_its_level_capture_format_and_rtcp_change() {
        let mut phase = Phase::default();
        let report = |reports, remote_highest| UplinkReport {
            rtp_sent: 100 * reports,
            reports,
            remote_highest,
            remote_jitter_ms: 1.25,
            ..UplinkReport::default()
        };
        phase.close("wait", (0, Some(report(1, 1_000))), Instant::now());
        phase.captured(PcmFormat {
            rate: 16_000,
            width: 2,
            channels: 1,
        });
        // A full-scale square wave, a -40 dBFS one and digital silence.
        phase.uplinked(&[i16::MIN; 320], Instant::now());
        phase.uplinked(&[328; 320], Instant::now());
        phase.uplinked(&[0; 320], Instant::now());
        let run = phase.close("run", (3, Some(report(3, 1_150))), Instant::now());
        let level = &run["level"];
        assert_eq!(
            (level["peak_dbfs"].as_f64(), level["rms_dbfs"].as_f64()),
            (Some(0.0), Some(-4.8))
        );
        assert_eq!(
            (level["above_50"].as_u64(), level["above_40"].as_u64()),
            (Some(2), Some(2))
        );
        assert_eq!(run["format"], json!({"rate": 16_000, "width": 2, "channels": 1}));
        let rtcp = &run["rtcp"];
        assert_eq!((rtcp["sent"].as_u64(), rtcp["reports"].as_u64()), (Some(200), Some(2)));
        assert_eq!(
            (rtcp["remote_received"].as_u64(), rtcp["jitter_ms"].as_f64()),
            (Some(150), Some(1.3))
        );
    }
}
