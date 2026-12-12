//! Original quiet two-tone acknowledgement; no recorded or borrowed audio.
use std::f64::consts::TAU;

pub(super) const SAMPLES: u32 = 3840;
const TONE: u32 = SAMPLES / 2;
const FADE: u32 = 240;

pub(super) fn samples() -> Vec<i16> {
    (0..SAMPLES)
        .map(|index| {
            let position = index % TONE;
            let edge = position.min(TONE - 1 - position).min(FADE);
            let fade = (1.0 - (std::f64::consts::PI * f64::from(edge) / f64::from(FADE)).cos()) / 2.0;
            let frequency = if index < TONE { 750.0 } else { 1000.0 };
            pcm(983.0 * fade * (TAU * frequency * f64::from(position) / 24_000.0).sin())
        })
        .collect()
}

/// The synthesized value is finite and bounded to +/-983. Decode its rounded
/// IEEE magnitude instead of using an unchecked float-to-integer cast.
fn pcm(value: f64) -> i16 {
    let value = value.round();
    if value.abs() < 1.0 {
        return 0;
    }
    let bits = value.abs().to_bits();
    let exponent = (bits >> 52) & 0x7ff;
    let significand = (bits & ((1_u64 << 52) - 1)) | (1_u64 << 52);
    let magnitude = i16::try_from(significand >> (1075 - exponent)).unwrap_or(983);
    if value.is_sign_negative() {
        -magnitude
    } else {
        magnitude
    }
}

// Each entry is a duration in 20 ms frames and its simultaneous MIDI pitches.
const SCORE: &[(u32, &[u8])] = &[
    (9, &[62]),              // D4
    (6, &[69]),              // A4
    (12, &[66, 74]),         // F#4 + D5
    (8, &[73]),              // C#5
    (13, &[69, 78]),         // A4 + F#5
    (46, &[62, 69, 74, 78]), // D major
];
pub(super) const CONNECT_DURATION: std::time::Duration = std::time::Duration::from_millis(1880);

pub(super) fn connect() -> Vec<i16> {
    let mut samples = Vec::new();
    for &(frames, notes) in SCORE {
        let length = frames * 480;
        let frequencies = notes
            .iter()
            .map(|&note| 440.0 * 2.0_f64.powf((f64::from(note) - 69.0) / 12.0));
        let voices: Vec<_> = frequencies.collect();
        let gain = 983.0 / f64::from(u8::try_from(voices.len()).unwrap_or(1));
        for index in 0..length {
            let attack = f64::from(index.min(240)) / 240.0;
            let release = f64::from((length - 1 - index).min(1200)) / 1200.0;
            let envelope = (1.0 - (std::f64::consts::PI * attack.min(release)).cos()) / 2.0;
            let time = TAU * f64::from(index) / 24_000.0;
            let chord: f64 = voices
                .iter()
                .map(|hz| {
                    let phase = time * hz;
                    0.88 * phase.sin() - 0.12 * (3.0 * phase).sin()
                })
                .sum();
            samples.push(pcm(gain * envelope * chord));
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    #[test]
    fn wake_earcon_waveform_has_bounded_peak_fades_dc_and_rising_tones() {
        let samples = super::samples();
        assert_eq!(samples.len(), 3840);
        let peak = samples.iter().map(|sample| sample.unsigned_abs()).max().unwrap();
        let mean = samples.iter().map(|&sample| f64::from(sample)).sum::<f64>() / 3840.0;
        let rms = energy(&samples).sqrt();
        assert!(peak <= 983);
        assert!(peak >= 970);
        assert!(rms.is_finite() && rms > 500.0 && rms < 700.0);
        assert!(mean.abs() <= 1.0);
        for tone in samples.as_chunks::<1920>().0 {
            assert_eq!((tone[0], tone[1919]), (0, 0));
            assert!(energy(&tone[..48]) < energy(&tone[480..1440]) / 100.0);
            assert!(energy(&tone[1872..]) < energy(&tone[480..1440]) / 100.0);
        }
        let crossings = |tone: &[i16]| tone.windows(2).filter(|pair| pair[0] <= 0 && pair[1] > 0).count();
        assert_eq!(crossings(&samples[..1920]), 60);
        assert_eq!(crossings(&samples[1920..]), 80);
        writeln!(std::io::stdout(),
        "wake_earcon waveform: samples=3840 rate=24000 duration_ms=160 peak={peak} rms={rms:.3} mean={mean:.6} crossings=60,80"
    ).unwrap();
    }

    fn energy(samples: &[i16]) -> f64 {
        samples.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>()
            / f64::from(u32::try_from(samples.len()).unwrap())
    }

    #[test]
    fn connect_chord_and_each_attack_release_stay_bounded() {
        let samples = super::connect();
        assert_eq!(samples.len(), 45_120);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((970..=983).contains(&peak));
        let mut offset = 0;
        for &(frames, _) in super::SCORE {
            let end = offset + usize::try_from(frames * 480).unwrap();
            assert_eq!((samples[offset], samples[end - 1]), (0, 0));
            offset = end;
        }
    }
}
