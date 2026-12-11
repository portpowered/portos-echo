//! A streaming voice effect for reply audio: the pitch raised and the
//! formants lifted by pitch-synchronous overlap-add (TD-PSOLA), then a
//! presence lift, at 24 kHz mono in 20 ms frames. Each frame in gives one
//! frame out, three frames late. Every buffer is sized when the effect is
//! made; a frame allocates nothing.
//!
//! Each frame: the input is low-passed against aliasing and kept, YIN finds
//! its period, analysis marks follow the period from peak to peak of a
//! 700 Hz low-passed copy, and two-period Hann grains around them are
//! squeezed by the formant ratio and laid down one period over the pitch
//! ratio apart. The output is read three frames behind, where no later grain
//! can still reach, and equalised.
mod voice_filter;
mod voice_pitch;

use crate::audio_sample::pcm16;
use std::f32::consts::{FRAC_1_SQRT_2, TAU};
use voice_filter::{Biquad, Cascade};
use voice_pitch::{LONGEST, Tracker, WINDOW};

/// Samples in one frame: 20 ms at 24 kHz.
pub const FRAME: usize = 480;
/// Input held, in samples: enough for the grains still to be laid down.
const CAPACITY: usize = 8 * FRAME;
/// One period per frame of input held.
const KEPT: usize = CAPACITY / FRAME;
/// Room after the input for the last grain's second half.
const OUTPUT: usize = CAPACITY + 2 * LONGEST;
/// The longest grain: two of the longest periods.
const GRAIN: usize = 2 * LONGEST;
/// Output is read this far behind the last input that may still move.
const DELAY: usize = 720;
/// Mark spacing and grain half-length where there is no pitch.
const UNVOICED: usize = 120;
/// Analysis marks kept: far more than the held input can carry.
const MARKS: usize = 128;

/// How far the voice moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceOptions {
    /// Pitch raise in semitones.
    pub semitones: u8,
    /// Formant lift in percent: 22 moves every formant up by 22%.
    pub formant_percent: u8,
    /// Presence lift at 3.5 kHz in decibels.
    pub presence_db: u8,
}

/// One stream of reply audio through the effect.
pub struct VoiceEffect {
    ratio: f32,
    formant: f32,
    squeeze: bool,
    guard: Cascade<4>,
    marking: Cascade<1>,
    presence: Cascade<4>,
    input: Box<[f32]>,
    lowered: Box<[f32]>,
    output: Box<[f32]>,
    filled: usize,
    tracker: Tracker,
    marks: Marks,
    cursor: f32,
    emitted: usize,
    grain: Box<[f32]>,
    window: Box<[f32]>,
}

impl VoiceEffect {
    /// Frames between a frame going in and its sound coming out.
    pub const LATENCY_FRAMES: usize = 3;
    /// The same in samples.
    pub const LATENCY: usize = Self::LATENCY_FRAMES * FRAME;

    #[must_use]
    pub fn new(options: VoiceOptions) -> Self {
        let formant = 1.0 + f32::from(options.formant_percent) / 100.0;
        Self {
            ratio: 2_f32.powf(f32::from(options.semitones) / 12.0),
            formant,
            squeeze: options.formant_percent > 0,
            guard: Cascade::butterworth_low_pass(0.8 * 12_000.0 / formant),
            marking: Cascade::butterworth_low_pass(700.0),
            presence: Cascade::new([
                Biquad::high_pass(150.0, FRAC_1_SQRT_2),
                Biquad::peak(3500.0, f32::from(options.presence_db), 0.8),
                Biquad::peak(7000.0, 3.0, 0.7),
                Biquad::peak(300.0, -4.0, 0.9),
            ]),
            input: vec![0.0; CAPACITY].into_boxed_slice(),
            lowered: vec![0.0; CAPACITY].into_boxed_slice(),
            output: vec![0.0; OUTPUT].into_boxed_slice(),
            filled: 0,
            tracker: Tracker::new(),
            marks: Marks::new(),
            cursor: 0.0,
            emitted: 0,
            grain: vec![0.0; GRAIN].into_boxed_slice(),
            window: vec![0.0; GRAIN].into_boxed_slice(),
        }
    }

    /// Forget the stream: the next frame starts a new one.
    pub fn reset(&mut self) {
        self.guard.reset();
        self.marking.reset();
        self.presence.reset();
        self.input.fill(0.0);
        self.lowered.fill(0.0);
        self.output.fill(0.0);
        self.filled = 0;
        self.tracker.reset();
        self.marks = Marks::new();
        self.cursor = 0.0;
        self.emitted = 0;
    }

    /// Take one frame and give the frame `LATENCY` samples behind it.
    pub fn process(&mut self, input: &[i16; FRAME], output: &mut [i16; FRAME]) {
        if self.filled + FRAME > CAPACITY {
            self.shift();
        }
        self.take(input);
        let limit = self.filled - FRAME;
        self.mark(limit);
        self.lay_grains(limit);
        self.emit(output);
    }

    fn take(&mut self, frame: &[i16; FRAME]) {
        let start = self.filled;
        let input = &mut self.input[start..start + FRAME];
        let lowered = &mut self.lowered[start..start + FRAME];
        for ((sample, kept), low) in frame.iter().zip(input).zip(lowered) {
            *kept = self.guard.run(f32::from(*sample) / 32768.0);
            *low = self.marking.run(*kept);
        }
        self.filled += FRAME;
        self.tracker
            .push(&self.input[self.filled.saturating_sub(WINDOW)..self.filled]);
    }

    /// Drop the oldest input frame and move every position with it.
    fn shift(&mut self) {
        self.input.copy_within(FRAME..self.filled, 0);
        self.lowered.copy_within(FRAME..self.filled, 0);
        self.output.copy_within(FRAME.., 0);
        self.output[OUTPUT - FRAME..].fill(0.0);
        self.filled -= FRAME;
        self.emitted = self.emitted.saturating_sub(FRAME);
        self.cursor = (self.cursor - float(FRAME)).max(0.0);
        self.marks.shift();
        self.tracker.shift();
    }

    /// Analysis marks one period apart, each on the low-passed peak near
    /// where the period puts it, up to `limit`.
    fn mark(&mut self, limit: usize) {
        loop {
            let at = self.marks.last();
            let next = if let Some(period) = self.tracker.period_at(at) {
                let guess = float(whole(float(at) + period));
                let (start, end) = (whole(guess - period / 4.0), whole(guess + period / 4.0));
                if end > limit {
                    break;
                }
                start + loudest(&self.lowered[start..end])
            } else {
                let guess = at + UNVOICED;
                if guess > limit {
                    break;
                }
                guess
            };
            self.marks.push(next.max(at + 1));
        }
    }

    /// Lay a grain from the mark nearest the output cursor, and move the
    /// cursor on by the raised period, until the marks run out.
    fn lay_grains(&mut self, limit: usize) {
        loop {
            self.marks.prune(self.cursor);
            let Some(centre) = self.marks.nearest(self.cursor) else {
                break;
            };
            let period = self.tracker.period_at(centre);
            let half = period.map_or(UNVOICED, whole);
            if centre + half > limit {
                break;
            }
            let step = period.map_or(float(UNVOICED), |period| period / self.ratio);
            self.lay(centre, half, step);
            self.cursor += step;
        }
    }

    fn lay(&mut self, centre: usize, half: usize, step: f32) {
        let start = centre.saturating_sub(half);
        let mut len = (centre + half - start).min(GRAIN);
        let window = &mut self.window[..len];
        hann(window);
        let source = &self.input[start..start + len];
        for ((grain, weight), sample) in self.grain.iter_mut().zip(window.iter()).zip(source) {
            *grain = sample * weight;
        }
        if self.squeeze && len > 8 {
            len = squeeze(&mut self.grain[..len], &mut self.window[..len], self.formant);
        }
        let Some(at) = whole(self.cursor).checked_sub(len / 2) else {
            return;
        };
        // Grains at an even spacing scaled by spacing over window area keep
        // the level without dividing by the overlap sample by sample.
        let area: f32 = self.window[..len].iter().sum();
        let gain = step / area.max(1e-9);
        if let Some(output) = self.output.get_mut(at..at + len) {
            for (out, grain) in output.iter_mut().zip(&self.grain[..len]) {
                *out += grain * gain;
            }
        }
    }

    fn emit(&mut self, output: &mut [i16; FRAME]) {
        if self.filled < self.emitted + DELAY + 2 * FRAME {
            output.fill(0);
            return;
        }
        let block = &self.output[self.emitted..self.emitted + FRAME];
        for (out, value) in output.iter_mut().zip(block) {
            *out = pcm16(f64::from(self.presence.run(*value)) * 32768.0);
        }
        self.emitted += FRAME;
    }
}

/// Analysis mark positions in the held input, oldest first.
struct Marks {
    at: [usize; MARKS],
    len: usize,
}

impl Marks {
    fn new() -> Self {
        Self { at: [0; MARKS], len: 1 }
    }

    fn last(&self) -> usize {
        self.at[self.len - 1]
    }

    fn push(&mut self, at: usize) {
        if self.len == MARKS {
            self.drop_front(1);
        }
        self.at[self.len] = at;
        self.len += 1;
    }

    fn drop_front(&mut self, count: usize) {
        self.at.copy_within(count..self.len, 0);
        self.len -= count;
    }

    /// Marks behind one that is itself behind the cursor are never nearest again.
    fn prune(&mut self, cursor: f32) {
        let behind = self.at[1..self.len]
            .iter()
            .take_while(|at| float(**at) <= cursor)
            .count();
        if behind > 0 {
            self.drop_front(behind);
        }
    }

    /// The mark nearest the cursor, unless it is the newest one.
    fn nearest(&self, cursor: f32) -> Option<usize> {
        let distance = |index: usize| (float(self.at[index]) - cursor).abs();
        let index = usize::from(self.len > 1 && distance(1) < distance(0));
        (index + 1 < self.len).then(|| self.at[index])
    }

    fn shift(&mut self) {
        for at in &mut self.at[..self.len] {
            *at = at.saturating_sub(FRAME);
        }
    }
}

/// A position in samples as a float. Every position here is below 2^16.
fn float(value: usize) -> f32 {
    f32::from(u16::try_from(value).unwrap_or(u16::MAX))
}

/// The whole part of a non-negative position; negatives give 0.
fn whole(value: f32) -> usize {
    usize::try_from(pcm16(f64::from(value).floor())).unwrap_or(0)
}

/// Index of the first largest value.
fn loudest(values: &[f32]) -> usize {
    let mut best = 0;
    for (index, value) in values.iter().enumerate() {
        if *value > values[best] {
            best = index;
        }
    }
    best
}

/// A symmetric Hann window over the slice, ends at zero, by rotation.
fn hann(window: &mut [f32]) {
    if window.len() < 2 {
        window.fill(1.0);
        return;
    }
    let angle = TAU / float(window.len() - 1);
    let (turn_cos, turn_sin) = (angle.cos(), angle.sin());
    let (mut cos, mut sin) = (1.0_f32, 0.0_f32);
    for weight in window {
        *weight = 0.5 - 0.5 * cos;
        (cos, sin) = (cos * turn_cos - sin * turn_sin, sin * turn_cos + cos * turn_sin);
    }
}

/// Resample the grain and its window, in place, to `1 / formant` of their
/// length by linear interpolation; returns the new length.
fn squeeze(grain: &mut [f32], window: &mut [f32], formant: f32) -> usize {
    let len = grain.len();
    let target = whole(float(len) / formant).clamp(8, len);
    let stride = float(len - 1) / float(target - 1);
    // Each read is at or after its write, so earlier writes are never read.
    for index in 0..target {
        let position = float(index) * stride;
        let below = whole(position).min(len - 1);
        let above = (below + 1).min(len - 1);
        let fraction = position - float(below);
        grain[index] = grain[below] + fraction * (grain[above] - grain[below]);
        window[index] = window[below] + fraction * (window[above] - window[below]);
    }
    target
}

#[cfg(test)]
#[path = "audio_voice/audio_voice_tests.rs"]
mod tests;
