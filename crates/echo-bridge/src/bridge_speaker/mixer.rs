//! One PCM clock for 20 ms frames of 24 kHz mono signed 16-bit audio.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const SAMPLES: usize = 480;
pub(super) type Frame = [i16; SAMPLES];
pub(super) type ClipId = u64;
pub(super) const MAX_CLIPS: usize = 4;
static IDS: AtomicU64 = AtomicU64::new(1);

const RELEASE_FRAMES: u8 = 15;
const ATTACK_STEP: u8 = 5;
const DUCK_GAIN: f32 = 0.251;

pub(super) enum Source {
    Earcon(Arc<[i16]>),
    Clip(Decoded),
    #[cfg(test)]
    Alarm,
}

pub(super) struct Decoded {
    pub(super) pcm: Arc<[i16]>,
    pub(super) looping: bool,
    pub(super) gain: f32,
}

struct Track {
    id: ClipId,
    pcm: Arc<[i16]>,
    cursor: usize,
    looping: bool,
    gain: f32,
    duckable: bool,
    lifecycle: Option<super::Lifecycle>,
}

impl Track {
    fn new(id: ClipId, source: Source) -> Self {
        let (pcm, looping, gain, duckable) = match source {
            Source::Earcon(pcm) => (pcm, false, 1.0, false),
            Source::Clip(clip) => (clip.pcm, clip.looping, clip.gain, true),
            #[cfg(test)]
            Source::Alarm => (super::alarm::samples().into(), true, 1.0, true),
        };
        Self {
            id,
            pcm,
            cursor: 0,
            looping,
            gain,
            duckable,
            lifecycle: None,
        }
    }

    fn position(&self, offset: usize) -> usize {
        let position = self.cursor + offset;
        if self.looping && !self.pcm.is_empty() {
            position % self.pcm.len()
        } else {
            position
        }
    }
}

pub(crate) struct Mixer {
    tracks: Vec<Track>,
    duck: u8,
    mix: [Sample; SAMPLES],
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            duck: 0,
            mix: [Sample::default(); SAMPLES],
        }
    }
}

impl Mixer {
    pub(super) fn add(&mut self, source: Source) -> ClipId {
        let id = IDS.fetch_add(1, Ordering::Relaxed);
        self.tracks.push(Track::new(id, source));
        id
    }

    pub(super) fn observe(&mut self, id: ClipId, lifecycle: super::Lifecycle) {
        if let Some(track) = self.tracks.iter_mut().find(|track| track.id == id) {
            track.lifecycle = Some(lifecycle);
        }
    }

    pub(super) fn stop(&mut self, id: Option<ClipId>) {
        self.tracks.retain(|track| {
            let keep = id.map_or(!track.duckable, |id| track.id != id);
            if !keep && let Some(lifecycle) = &track.lifecycle {
                lifecycle.end(track.id, "stop");
            }
            keep
        });
    }

    pub(super) fn stop_clip(&mut self, id: Option<ClipId>) {
        if id.is_none() || self.tracks.iter().any(|track| track.duckable && Some(track.id) == id) {
            self.stop(id);
        }
    }

    pub(super) fn clip_count(&self) -> usize {
        self.tracks.iter().filter(|track| track.duckable).count()
    }

    pub(super) fn cursor_fence(&self) -> ClipId {
        self.tracks.last().map_or(0, |track| track.id)
    }

    fn next_duck(&self, reply: bool) -> u8 {
        if reply {
            (self.duck + ATTACK_STEP).min(RELEASE_FRAMES)
        } else {
            self.duck.saturating_sub(1)
        }
    }

    pub(super) fn render(&mut self, reply: Option<&Frame>) -> Frame {
        let duck = f32::from(self.next_duck(reply.is_some())) / f32::from(RELEASE_FRAMES);
        let clip_gain = 1.0 - (1.0 - DUCK_GAIN) * duck;
        self.mix.fill(Sample::default());
        if let Some(reply) = reply {
            for (sample, &voice) in self.mix.iter_mut().zip(reply) {
                sample.add(f32::from(voice));
            }
        }
        for track in &self.tracks {
            let gain = if track.duckable {
                track.gain * clip_gain
            } else {
                track.gain
            };
            for (offset, sample) in self.mix.iter_mut().enumerate() {
                if let Some(&pcm) = track.pcm.get(track.position(offset)) {
                    sample.add(f32::from(pcm) * gain);
                }
            }
        }
        std::array::from_fn(|offset| self.mix[offset].pcm())
    }

    /// Commit only after the bounded transport accepts the frame. A cancelled
    /// send leaves the source cursors and envelope in their previous state.
    pub(super) fn advance(&mut self, reply: bool, through: ClipId) {
        self.duck = self.next_duck(reply);
        self.tracks.retain_mut(|track| {
            if track.id > through {
                return true;
            }
            track.cursor = track.position(SAMPLES);
            let keep = track.cursor < track.pcm.len();
            if !keep && let Some(lifecycle) = &track.lifecycle {
                lifecycle.end(track.id, "end");
            }
            keep
        });
    }

    pub(super) fn has_tracks(&self) -> bool {
        !self.tracks.is_empty()
    }

    pub(super) fn has_clip(&self) -> bool {
        self.tracks.iter().any(|track| track.duckable && track.gain > 0.0)
    }

    #[cfg(test)]
    pub(super) fn next_frame(&mut self, reply: Option<&Frame>) -> Frame {
        let frame = self.render(reply);
        self.advance(reply.is_some(), self.cursor_fence());
        frame
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    value: f32,
    mixed: bool,
}

impl Sample {
    fn add(&mut self, value: f32) {
        self.mixed |= self.value != 0.0 && value != 0.0;
        self.value += value;
    }

    fn pcm(self) -> i16 {
        // Preserve single-source PCM, including the earcons. Above the knee,
        // soften sums on either polarity toward +/-32766.
        const KNEE: f32 = 30_000.0;
        const HEADROOM: f32 = 2766.0;
        let peak = self.value.abs();
        let output = if self.mixed && peak > KNEE {
            let excess = peak - KNEE;
            (KNEE + HEADROOM * excess / (HEADROOM + excess)).copysign(self.value)
        } else {
            self.value
        };
        pcm16(output)
    }
}

pub(super) fn pcm16(value: f32) -> i16 {
    let rounded = value.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX));
    if rounded == 0.0 {
        return 0;
    }
    // The rounded value is an integer in the signed 16-bit range. Recover
    // its magnitude from its IEEE significand and apply the sign separately.
    let bits = rounded.to_bits();
    let exponent = (bits >> 23) & 0xff;
    let significand = (bits & 0x7f_ffff) | (1 << 23);
    let magnitude = i32::try_from(significand >> (150 - exponent)).unwrap_or_default();
    i16::try_from(if rounded.is_sign_negative() {
        -magnitude
    } else {
        magnitude
    })
    .unwrap_or_default()
}
