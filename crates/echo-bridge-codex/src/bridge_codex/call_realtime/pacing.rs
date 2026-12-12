//! How evenly the uplink's frames reached the peer: frames per whole second
//! (least and most), the longest gap between frames and the loudest sample.
//! GPT-Live is clocked by the input audio, so a voice that never takes its turn
//! could be one whose uplink stalled even while the run's frame count looks
//! whole (dev.73: 1403 frames over a 28 s attempt).
use echo_media::PcmFrame;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

#[derive(Default)]
pub(in crate::bridge_codex) struct Pacing {
    first: Option<Instant>,
    last: Option<Instant>,
    frames: u32,
    longest_gap: Duration,
    /// The whole second, from the first frame, now being counted, and its frames.
    second: u64,
    in_second: u32,
    least: Option<u32>,
    most: u32,
    peak: u16,
}

impl Pacing {
    /// One frame reached the peer at `now`.
    pub(in crate::bridge_codex) fn add(&mut self, frame: &PcmFrame, now: Instant) {
        let first = *self.first.get_or_insert(now);
        self.gap_until(now);
        self.seconds_until(now.saturating_duration_since(first).as_secs());
        self.last = Some(now);
        (self.frames, self.in_second) = (self.frames.saturating_add(1), self.in_second.saturating_add(1));
        let loudest = frame.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
        self.peak = self.peak.max(loudest);
    }

    /// The fields from the first frame until `now`, a silence up to `now`
    /// included, and start over.
    pub(in crate::bridge_codex) fn take(&mut self, now: Instant) -> Value {
        if let Some(first) = self.first {
            self.gap_until(now);
            self.seconds_until(now.saturating_duration_since(first).as_secs());
        }
        let millis = |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let fields = json!({
            "frames": self.frames,
            "ms": self.first.map(|first| millis(now.saturating_duration_since(first))),
            "per_second_min": self.least,
            "per_second_max": self.least.map(|_| self.most),
            "longest_gap_ms": millis(self.longest_gap),
            "peak": self.peak,
        });
        *self = Self::default();
        fields
    }

    fn gap_until(&mut self, now: Instant) {
        if let Some(last) = self.last {
            self.longest_gap = self.longest_gap.max(now.saturating_duration_since(last));
        }
    }

    /// Close every whole second before `second`; a second with no frame counts 0.
    fn seconds_until(&mut self, second: u64) {
        while self.second < second {
            self.least = Some(self.least.map_or(self.in_second, |least| least.min(self.in_second)));
            self.most = self.most.max(self.in_second);
            (self.second, self.in_second) = (self.second + 1, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stall_shows_as_the_longest_gap_and_an_empty_second() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut pacing = Pacing::default();
        // 50 frames a second for two seconds, nothing for 1.5 s, then a burst
        // of 75 frames at once: the frame count alone looks whole.
        for frame in 0..100 {
            pacing.add(&[0; 320], at(frame * 20));
        }
        for _ in 0..75 {
            pacing.add(&[-300; 320], at(3_480));
        }
        let fields = pacing.take(at(4_000));
        assert_eq!(
            fields,
            json!({"frames": 175, "ms": 4_000, "per_second_min": 0, "per_second_max": 75,
                "longest_gap_ms": 1_500, "peak": 300})
        );
        assert_eq!(pacing.take(at(5_000))["frames"], 0);
    }

    #[test]
    fn a_silence_after_the_last_frame_counts_as_a_gap() {
        let start = Instant::now();
        let mut pacing = Pacing::default();
        pacing.add(&[0; 320], start);
        let fields = pacing.take(start + Duration::from_millis(2_500));
        assert_eq!(
            (fields["longest_gap_ms"].clone(), fields["per_second_min"].clone()),
            (json!(2_500), json!(0))
        );
    }
}
