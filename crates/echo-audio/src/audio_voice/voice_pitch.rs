//! The voice's period, frame by frame: YIN on the last 40 ms, then the
//! stream's repairs for octave slips, short dropouts and a syllable's quiet
//! start. Plain difference sums: no transform, no allocation.
use super::{FRAME, KEPT, float};

/// Shortest and longest periods searched, in samples: 500 Hz and 90 Hz.
pub(super) const SHORTEST: usize = 48;
pub(super) const LONGEST: usize = 266;
/// YIN looks at the last two frames.
pub(super) const WINDOW: usize = 2 * FRAME;
/// Windows quieter than this RMS have no pitch.
const GATE: f32 = 0.003;
/// The normalised difference must dip below this to be a period.
const THRESHOLD: f32 = 0.3;
/// A period this close to double or half the last one is an octave slip.
const SLIP: f32 = 0.12;
/// A gap of fewer frames than this, louder than the RMS, keeps the last period.
const HOLD_FRAMES: u8 = 4;
const HOLD_RMS: f32 = 0.004;

pub(super) struct Tracker {
    /// One period per frame held in the effect's input, oldest first.
    periods: [Option<f32>; KEPT],
    len: usize,
    last: Option<f32>,
    gap: u8,
    /// The previous window's RMS.
    level: f32,
    difference: [f32; LONGEST + 1],
}

impl Tracker {
    pub(super) fn new() -> Self {
        Self {
            periods: [None; KEPT],
            len: 0,
            last: None,
            gap: 0,
            level: 0.0,
            difference: [0.0; LONGEST + 1],
        }
    }

    pub(super) fn reset(&mut self) {
        self.periods = [None; KEPT];
        self.len = 0;
        self.last = None;
        self.gap = 0;
        self.level = 0.0;
    }

    /// The input dropped its oldest frame.
    pub(super) fn shift(&mut self) {
        if self.len > 0 {
            self.periods.copy_within(1..self.len, 0);
            self.len -= 1;
        }
    }

    /// The period of the window ending with the frame just taken.
    pub(super) fn push(&mut self, window: &[f32]) {
        let found = if window.len() == WINDOW {
            yin(window, &mut self.difference)
        } else {
            None
        };
        let level = rms(window);
        let mut period = found.map(|period| self.unslipped(period));
        if period.is_none() && self.last.is_some() && self.gap < HOLD_FRAMES && level > HOLD_RMS {
            // Bridge a short dropout instead of letting the voice drop an octave.
            period = self.last;
            self.gap += 1;
        } else {
            self.gap = 0;
        }
        self.last = period;
        if let (Some(found), Some(previous)) = (period, self.len.checked_sub(1))
            && self.periods[previous].is_none()
            && self.level > HOLD_RMS
        {
            // A syllable's quiet start takes the next frame's period.
            self.periods[previous] = Some(found);
        }
        self.level = level;
        if self.len == KEPT {
            self.shift();
        }
        self.periods[self.len] = period;
        self.len += 1;
    }

    fn unslipped(&self, mut period: f32) -> f32 {
        if let Some(last) = self.last {
            for factor in [2.0, 0.5] {
                if (period * factor / last - 1.0).abs() < SLIP {
                    period *= factor;
                }
            }
        }
        // Repaired periods stay where the effect's buffers can hold their grains.
        period.clamp(float(SHORTEST) / 2.0, float(LONGEST))
    }

    /// The period at sample `at` of the input, between its frame's and the next one's.
    pub(super) fn period_at(&self, at: usize) -> Option<f32> {
        let last = self.len.checked_sub(1)?;
        let index = at / FRAME;
        let here = self.periods[index.min(last)]?;
        let Some(next) = self.periods[(index + 1).min(last)] else {
            return Some(here);
        };
        Some(here + float(at - index * FRAME) / float(FRAME) * (next - here))
    }
}

pub(super) fn rms(window: &[f32]) -> f32 {
    let sum: f32 = window.iter().map(|value| value * value).sum();
    (sum / float(window.len().max(1))).sqrt()
}

/// YIN (de Cheveigné and Kawahara): the first dip of the cumulative mean
/// normalised difference below the threshold, refined by a parabola.
fn yin(window: &[f32], difference: &mut [f32; LONGEST + 1]) -> Option<f32> {
    if rms(window) < GATE {
        return None;
    }
    let span = WINDOW - LONGEST;
    let head = &window[..span];
    let mut total = 0.0_f32;
    difference[0] = 1.0;
    for lag in 1..=LONGEST {
        let sum = squared_distance(head, &window[lag..lag + span]);
        total += sum;
        difference[lag] = sum * float(lag) / total.max(1e-12);
    }
    let lag = (SHORTEST..LONGEST).find(|&lag| difference[lag] < THRESHOLD && difference[lag] <= difference[lag + 1])?;
    let (before, at, after) = (difference[lag - 1], difference[lag], difference[lag + 1]);
    let curve = before - 2.0 * at + after;
    let offset = if curve > 1e-12 {
        0.5 * (before - after) / curve
    } else {
        0.0
    };
    Some(float(lag) + offset)
}

/// Sum of squared differences, four lanes at a time.
fn squared_distance(left: &[f32], right: &[f32]) -> f32 {
    let mut lanes = [0.0_f32; 4];
    let (left_chunks, left_rest) = left.as_chunks::<4>();
    let (right_chunks, right_rest) = right.as_chunks::<4>();
    for (one, two) in left_chunks.iter().zip(right_chunks) {
        for lane in 0..4 {
            let gap = one[lane] - two[lane];
            lanes[lane] += gap * gap;
        }
    }
    let rest: f32 = left_rest
        .iter()
        .zip(right_rest)
        .map(|(one, two)| (one - two) * (one - two))
        .sum();
    lanes.iter().sum::<f32>() + rest
}
