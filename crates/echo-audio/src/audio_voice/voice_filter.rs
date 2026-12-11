//! Biquad sections designed from the Audio EQ Cookbook (Robert Bristow-Johnson).
//! A Butterworth filter of even order is a cascade of cookbook sections at the
//! same corner, one per conjugate pole pair: both are bilinear transforms
//! warped at the corner, so the cascade matches the textbook design.
use std::f32::consts::{PI, TAU};

const RATE: f32 = 24_000.0;

/// One second-order section in transposed direct form II.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    state: [f32; 2],
}

impl Biquad {
    fn normalised(b: [f32; 3], a: [f32; 3]) -> Self {
        let scale = 1.0 / a[0];
        Self {
            b: b.map(|value| value * scale),
            a: [a[1] * scale, a[2] * scale],
            state: [0.0; 2],
        }
    }

    /// A second-order low-pass at `hertz`.
    pub(super) fn low_pass(hertz: f32, q: f32) -> Self {
        let (cos, alpha) = corner(hertz, q);
        let side = (1.0 - cos) / 2.0;
        Self::normalised([side, 1.0 - cos, side], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// A second-order high-pass at `hertz`.
    pub(super) fn high_pass(hertz: f32, q: f32) -> Self {
        let (cos, alpha) = corner(hertz, q);
        let side = f32::midpoint(1.0, cos);
        Self::normalised([side, -(1.0 + cos), side], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// A peaking bell of `decibels` at `hertz`.
    pub(super) fn peak(hertz: f32, decibels: f32, q: f32) -> Self {
        let (cos, alpha) = corner(hertz, q);
        let gain = 10_f32.powf(decibels / 40.0);
        Self::normalised(
            [1.0 + alpha * gain, -2.0 * cos, 1.0 - alpha * gain],
            [1.0 + alpha / gain, -2.0 * cos, 1.0 - alpha / gain],
        )
    }

    fn run(&mut self, input: f32) -> f32 {
        let output = self.b[0] * input + self.state[0];
        self.state[0] = self.b[1] * input - self.a[0] * output + self.state[1];
        self.state[1] = self.b[2] * input - self.a[1] * output;
        output
    }
}

fn corner(hertz: f32, q: f32) -> (f32, f32) {
    let omega = TAU * hertz / RATE;
    (omega.cos(), omega.sin() / (2.0 * q))
}

/// Sections run one after another on each sample.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cascade<const N: usize> {
    sections: [Biquad; N],
}

impl<const N: usize> Cascade<N> {
    pub(super) fn new(sections: [Biquad; N]) -> Self {
        Self { sections }
    }

    /// A Butterworth low-pass of order `2 * N` at `hertz`.
    pub(super) fn butterworth_low_pass(hertz: f32) -> Self {
        let order = f32::from(u8::try_from(2 * N).unwrap_or(u8::MAX));
        let mut pair = 0.0_f32;
        Self::new([(); N].map(|()| {
            pair += 1.0;
            // The pole pair's quality: 1 / (2 sin((2k - 1) pi / 2n)).
            let q = 1.0 / (2.0 * ((2.0 * pair - 1.0) * PI / (2.0 * order)).sin());
            Biquad::low_pass(hertz, q)
        }))
    }

    pub(super) fn run(&mut self, input: f32) -> f32 {
        self.sections
            .iter_mut()
            .fold(input, |value, section| section.run(value))
    }

    pub(super) fn reset(&mut self) {
        for section in &mut self.sections {
            section.state = [0.0; 2];
        }
    }
}
