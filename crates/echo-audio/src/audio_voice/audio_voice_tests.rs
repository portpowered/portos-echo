//! T1: synthetic voices through the effect, frame by frame as the pacer runs it.
use super::voice_filter::{Biquad, Cascade};
use super::*;
use crate::audio_sample::pcm16;
use std::f64::consts::TAU;

const RATE: f64 = 24_000.0;

/// The options the owner listened to at +12.
fn miku() -> VoiceOptions {
    VoiceOptions {
        semitones: 12,
        formant_percent: 22,
        presence_db: 17,
    }
}

/// A glottal-like voice: harmonics of `pitch` falling 6 dB an octave, lifted
/// around 700 and 1200 Hz, with a slight vibrato so no two periods are equal.
fn voice(pitch: f64, sample: usize, peak: f64) -> i16 {
    let time = f64::from(u32::try_from(sample).unwrap()) / RATE;
    let phase = pitch * time + 0.15 * (TAU * 5.0 * time).sin();
    let value: f64 = (1..=40)
        .map(f64::from)
        .map(|harmonic| {
            let hertz = harmonic * pitch;
            let lift = 1.0
                + 2.0 / (1.0 + ((hertz - 700.0) / 150.0).powi(2))
                + 1.0 / (1.0 + ((hertz - 1200.0) / 200.0).powi(2));
            lift / harmonic * (TAU * harmonic * phase).sin()
        })
        .sum();
    pcm16(peak * value / 3.0)
}

/// Run `frames` frames of `input(sample)` through `effect`, output concatenated.
fn run(effect: &mut VoiceEffect, frames: usize, mut input: impl FnMut(usize) -> i16) -> Vec<i16> {
    let mut out = Vec::with_capacity(frames * FRAME);
    let mut block = [0_i16; FRAME];
    for frame in 0..frames {
        let pcm: [i16; FRAME] = std::array::from_fn(|index| input(frame * FRAME + index));
        effect.process(&pcm, &mut block);
        out.extend_from_slice(&block);
    }
    out
}

/// The test's own pitch estimate: the first dip of YIN's cumulative mean
/// normalised difference over 60 to 600 Hz.
fn pitch_of(samples: &[i16]) -> Option<f64> {
    let values: Vec<f64> = samples.iter().map(|sample| f64::from(*sample)).collect();
    let span = values.len() - 400;
    let mut total = 0.0;
    let mut normalised = vec![1.0];
    for lag in 1..=400 {
        let sum: f64 = (0..span)
            .map(|index| (values[index] - values[index + lag]).powi(2))
            .sum();
        total += sum;
        normalised.push(sum * f64::from(u32::try_from(lag).unwrap()) / total.max(1e-9));
    }
    let lag = (40..400).find(|&lag| normalised[lag] < 0.25 && normalised[lag] <= normalised[lag + 1])?;
    Some(RATE / f64::from(u32::try_from(lag).unwrap()))
}

fn assert_near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual / expected - 1.0).abs() < tolerance,
        "{actual:.1} Hz is not within {tolerance} of {expected:.1} Hz"
    );
}

#[test]
fn voice_raises_the_pitch_by_its_semitones() {
    for semitones in [12, 10, 5] {
        let options = VoiceOptions {
            semitones,
            formant_percent: (18 * semitones + 5) / 10,
            presence_db: 17,
        };
        let wanted = 2_f64.powf(f64::from(semitones) / 12.0);
        let dry: Vec<i16> = (0..60 * FRAME).map(|sample| voice(150.0, sample, 12_000.0)).collect();
        let out = run(&mut VoiceEffect::new(options), 60, |sample| dry[sample]);
        // Past the onset, every 40 ms stretch sings the note it was given, raised.
        for start in (20..56).step_by(4).map(|frame| frame * FRAME) {
            let given = pitch_of(&dry[start - VoiceEffect::LATENCY..][..2 * FRAME]).unwrap();
            let heard = pitch_of(&out[start..start + 2 * FRAME]).unwrap();
            assert_near(heard, given * wanted, 0.03);
        }
    }
}

#[test]
fn voice_holds_its_output_back_three_frames() {
    // Silence, then a voice from frame 10: the first sound comes out three frames later.
    let onset = 10 * FRAME;
    let out = run(&mut VoiceEffect::new(miku()), 30, |sample| {
        if sample < onset {
            0
        } else {
            voice(150.0, sample, 12_000.0)
        }
    });
    let first = out.iter().position(|sample| sample.unsigned_abs() > 64).unwrap();
    let late = first - onset;
    // The first grain is centred on the first mark, half a grain before it.
    assert!(
        (VoiceEffect::LATENCY - 160..=VoiceEffect::LATENCY + 40).contains(&late),
        "first sound {late} samples after the onset"
    );
    let start = run(&mut VoiceEffect::new(miku()), 3, |sample| {
        voice(150.0, sample, 12_000.0)
    });
    assert_eq!(start, vec![0; VoiceEffect::LATENCY]);
}

#[test]
fn voice_keeps_silence_silent_and_reset_starts_over() {
    let mut effect = VoiceEffect::new(miku());
    assert_eq!(run(&mut effect, 40, |_| 0), vec![0; 40 * FRAME]);
    let fresh = run(&mut VoiceEffect::new(miku()), 30, |sample| {
        voice(180.0, sample, 9_000.0)
    });
    let first = run(&mut effect, 30, |sample| voice(180.0, sample, 9_000.0));
    assert_ne!(first, fresh, "the earlier silence moved the stream");
    effect.reset();
    assert_eq!(run(&mut effect, 30, |sample| voice(180.0, sample, 9_000.0)), fresh);
    effect.reset();
    assert_eq!(run(&mut effect, 10, |_| 0), vec![0; 10 * FRAME]);
}

#[test]
fn voice_survives_full_scale_input() {
    let mut effect = VoiceEffect::new(miku());
    let mut noise = 0x1234_5678_u32;
    let loud = run(&mut effect, 20, |sample| {
        if (sample / 80) % 2 == 0 { i16::MAX } else { i16::MIN }
    });
    assert!(loud.iter().any(|sample| sample.unsigned_abs() > 16_000));
    run(&mut effect, 20, |_| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        i16::from_le_bytes([noise.to_le_bytes()[2], noise.to_le_bytes()[3]])
    });
    let finite = |values: &[f32]| values.iter().all(|value| value.is_finite());
    assert!(finite(&effect.input) && finite(&effect.output) && finite(&effect.lowered));
    // Nothing is left ringing or poisoned: a quiet voice afterwards is still raised.
    let after = run(&mut effect, 40, |sample| voice(150.0, sample, 3_000.0));
    assert_near(pitch_of(&after[30 * FRAME..32 * FRAME]).unwrap(), 300.0, 0.04);
}

/// Gain of `filter` for a sine at `hertz`, from its settled peak.
fn gain<const N: usize>(mut filter: Cascade<N>, hertz: f64) -> f64 {
    let mut peak = 0.0_f32;
    for sample in 0..24_000_u32 {
        let value = (TAU * hertz * f64::from(sample) / RATE).sin();
        let out = filter.run(f32::from(pcm16(value * 16_384.0)) / 16_384.0);
        if sample > 12_000 {
            peak = peak.max(out.abs());
        }
    }
    f64::from(peak)
}

#[test]
fn voice_filters_match_their_designs() {
    let decibels = |ratio: f64| 20.0 * ratio.log10();
    let guard = Cascade::<4>::butterworth_low_pass(6000.0);
    assert!(decibels(gain(guard, 200.0)).abs() < 0.05);
    assert!((decibels(gain(guard, 6000.0)) + 3.01).abs() < 0.1);
    // Eighth order: 48 dB an octave well above the corner.
    assert!(decibels(gain(guard, 10_000.0)) < -30.0);
    let marking = Cascade::<1>::butterworth_low_pass(700.0);
    assert!((decibels(gain(marking, 700.0)) + 3.01).abs() < 0.1);
    let low_cut = Cascade::new([Biquad::high_pass(150.0, std::f32::consts::FRAC_1_SQRT_2)]);
    assert!((decibels(gain(low_cut, 150.0)) + 3.01).abs() < 0.1);
    assert!(decibels(gain(low_cut, 3000.0)).abs() < 0.05);
    let presence = Cascade::new([Biquad::peak(3500.0, 17.0, 0.8)]);
    assert!((decibels(gain(presence, 3500.0)) - 17.0).abs() < 0.1);
    assert!(decibels(gain(presence, 300.0)).abs() < 0.5);
}
