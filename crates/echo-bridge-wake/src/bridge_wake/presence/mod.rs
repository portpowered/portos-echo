use super::{Schedule, Timers};
use crate::bridge_camera::{
    OwnCamera,
    stream::{FrameBus, FrameRequest, FrameSub, StreamEnd},
};
use crate::bridge_wake::admission::Voice;
use echo_svc_cron::presence::{Facts, Presence, PresenceState};
use jiff::Timestamp;
use serde_json::json;
use std::time::Duration;
use tokio::time::Instant;
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

const PERIOD: Duration = Duration::from_millis(500);
const MAX_GAP: Duration = Duration::from_secs(2);
const WIDTH: usize = 80;
const HEIGHT: usize = 60;
type Luma = Box<[u8]>;

pub(super) fn bus(camera: &OwnCamera) -> Option<FrameBus> {
    Some(FrameBus::new(
        camera.presence_source()?,
        FrameRequest {
            interval: PERIOD,
            max_bytes: echo_contracts::endpoint::MAX_SNAPSHOT_BYTES,
            max_duration: Duration::from_secs(3600),
            look: false,
            look_hz: None,
            frames: true,
        },
    ))
}

pub(super) struct Motion {
    feed: Option<FrameSub>,
    anchor: Instant,
    next: Instant,
    pub(super) covered: bool,
    samples: Samples,
}

#[derive(Default)]
struct Samples {
    revision: u64,
    previous: Option<(Instant, Luma)>,
    presence: Presence,
}

impl Motion {
    fn new(bus: &FrameBus, now: Instant) -> Self {
        let mut motion = Self {
            feed: None,
            anchor: now,
            next: now + PERIOD,
            covered: false,
            samples: Samples::default(),
        };
        motion.open(bus);
        motion
    }

    fn open(&mut self, bus: &FrameBus) {
        match bus.subscribe(PERIOD) {
            Ok(feed) => {
                self.feed = Some(feed);
                self.covered = false;
            }
            Err(end) => self.pause(end),
        }
    }

    fn pause(&mut self, end: StreamEnd) {
        self.feed = None;
        self.samples = Samples::default();
        self.covered = matches!(end, StreamEnd::Shuttered | StreamEnd::Muted | StreamEnd::Camera);
    }

    /// A poll can produce facts only on a new, decodable frame from a live feed.
    fn sample(&mut self, bus: &FrameBus, now: Instant, threshold: f64) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + PERIOD;
        let Some(feed) = &mut self.feed else {
            self.open(bus);
            return false;
        };
        let (frame, revision) = match feed.try_recv() {
            Ok(Some(frame)) => frame,
            Ok(None) => return false,
            Err(end) => {
                self.pause(end);
                return false;
            }
        };
        let Some(pixels) = gray(&frame.jpeg) else {
            self.samples = Samples::default();
            return false;
        };
        match feed.still_latest(&frame) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(end) => {
                self.pause(end);
                return false;
            }
        }
        self.samples.update(
            now,
            now.saturating_duration_since(self.anchor),
            revision,
            pixels,
            threshold,
        );
        true
    }

    pub(super) fn check(&self, want: PresenceState, armed_at: Instant, min_absent: Duration) -> Option<Facts> {
        self.samples
            .presence
            .check(want, armed_at.saturating_duration_since(self.anchor), min_absent)
    }
}

impl Samples {
    fn update(&mut self, now: Instant, at: Duration, revision: u64, pixels: Luma, threshold: f64) {
        if self.revision != revision
            || self
                .previous
                .as_ref()
                .is_some_and(|(last, _)| now.saturating_duration_since(*last) >= MAX_GAP)
        {
            *self = Self {
                revision,
                ..Self::default()
            };
        }
        let seen = self
            .previous
            .as_ref()
            .is_some_and(|(_, previous)| difference(previous, &pixels) > threshold);
        self.previous = Some((now, pixels));
        self.presence.sample(at, seen, None);
    }
}

fn gray(jpeg: &[u8]) -> Option<Luma> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::Luma)
        .set_max_width(4096)
        .set_max_height(4096)
        .set_use_unsafe(false);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    if width == 0 || height == 0 || width * height != pixels.len() {
        return None;
    }
    Some(
        (0..WIDTH * HEIGHT)
            .map(|i| {
                let x = (i % WIDTH) * width / WIDTH;
                let y = (i / WIDTH) * height / HEIGHT;
                pixels[y * width + x]
            })
            .collect(),
    )
}

fn difference(old: &[u8], new: &[u8]) -> f64 {
    let total: u32 = old.iter().zip(new).map(|(a, b)| u32::from(a.abs_diff(*b))).sum();
    f64::from(total) / 4800.0
}

impl Timers {
    pub(super) fn presence_deadline(&self, schedule: &mut Schedule, now: Instant) -> Option<Instant> {
        let bus = self.0.presence_camera.as_ref()?;
        let parked = self.0.voice.get().is_some_and(Voice::has_park);
        let enabled = if parked {
            self.0.wakes.park_presence_camera && schedule.watches.values().any(|watch| watch.condition.presence())
        } else {
            schedule.watches.values().any(|watch| watch.condition.presence())
                || schedule.loops.values().any(super::session_loop::Loop::presence)
        };
        if !enabled {
            schedule.presence = None;
            return None;
        }
        Some(schedule.presence.get_or_insert_with(|| Motion::new(bus, now)).next)
    }

    pub(super) fn poll_presence(&self, schedule: &mut Schedule, voice: &Voice, wall: Timestamp, now: Instant) {
        let Some(bus) = self.0.presence_camera.as_ref() else {
            return;
        };
        let Some(motion) = &mut schedule.presence else { return };
        if !motion.sample(bus, now, self.0.wakes.motion_threshold.value()) {
            return;
        }
        let watches: Vec<_> = schedule
            .watches
            .iter()
            .filter_map(|(id, watch)| Some((id.clone(), watch.condition.presence_facts(motion)?)))
            .collect();
        let loops: Vec<_> = schedule
            .loops
            .iter()
            .filter_map(|(id, entry)| Some((id.clone(), entry.presence_facts(motion)?)))
            .collect();
        for (id, facts) in watches {
            if let Some(mut due) = schedule.cron.finish_watch(&id, wall) {
                let facts = (wall < due.at).then(|| json!({"presence":facts}));
                self.post_watch(schedule, voice, &mut due, facts);
            }
        }
        for (id, facts) in loops {
            self.finish_condition_loop(schedule, voice, &id, wall, json!({"presence":facts}));
        }
    }
}

#[cfg(test)]
mod tests;
