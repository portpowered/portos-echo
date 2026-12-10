//! Decode only admitted PCM WAV or MP3, outside speaker playback.
use super::mixer::Decoded;
use echo_audio::PcmResampler;
use std::{io::Cursor, time::Duration};
use symphonia::core::{
    codecs::audio::{
        AudioDecoder, AudioDecoderOptions,
        well_known::{
            CODEC_ID_MP3, CODEC_ID_PCM_F32LE, CODEC_ID_PCM_F64LE, CODEC_ID_PCM_S16LE, CODEC_ID_PCM_S24LE,
            CODEC_ID_PCM_S32LE, CODEC_ID_PCM_U8,
        },
    },
    formats::{FormatOptions, FormatReader, TrackType, probe::Hint},
    io::{MediaSourceStream, MediaSourceStreamOptions},
    meta::MetadataOptions,
};

pub(super) const LIMIT: usize = 10 * 1024 * 1024;
pub(super) const DURATION: Duration = Duration::from_secs(600);
const OUTPUT_RATE: u32 = 24_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClipError {
    InvalidArguments,
    TooLarge,
    TooLong,
    Decode,
    Fetch,
    Busy,
    Unavailable,
}

impl ClipError {
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::InvalidArguments => "invalid_arguments",
            Self::TooLarge => "too_large",
            Self::TooLong => "too_long",
            Self::Decode => "decode_failed",
            Self::Fetch => "fetch_failed",
            Self::Busy => "busy",
            Self::Unavailable => "speaker_unavailable",
        }
    }
}

pub(super) fn check_size(size: usize) -> Result<(), ClipError> {
    if size > LIMIT { Err(ClipError::TooLarge) } else { Ok(()) }
}

pub(super) fn decode(bytes: &[u8], limit: Duration) -> Result<Decoded, ClipError> {
    check_size(bytes.len())?;
    let wav = bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE");
    if !wav && !bytes.starts_with(b"ID3") && !mpeg_sync(bytes) {
        return Err(ClipError::Decode);
    }
    let source = MediaSourceStream::new(
        Box::new(Cursor::new(bytes.to_vec())),
        MediaSourceStreamOptions::default(),
    );
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|_| ClipError::Decode)?;
    let track = format.default_track(TrackType::Audio).ok_or(ClipError::Decode)?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or(ClipError::Decode)?;
    if (wav && !pcm_codec(params.codec)) || (!wav && params.codec != CODEC_ID_MP3) {
        return Err(ClipError::Decode);
    }
    let rate = params
        .sample_rate
        .filter(|rate| (1_000..=192_000).contains(rate))
        .ok_or(ClipError::Decode)?;
    let max_frames = frame_limit(rate, limit.min(DURATION));
    if track.num_frames.is_some_and(|frames| frames > max_frames) {
        return Err(ClipError::TooLong);
    }
    let expected_frames = if wav { track.num_frames } else { None };
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| ClipError::Decode)?;
    let decoded = packets(format.as_mut(), decoder, id, rate, max_frames)?;
    if let Some(expected) = expected_frames
        && u64::try_from(decoded.len()).ok() != Some(expected)
    {
        return Err(ClipError::Decode);
    }
    let pcm = resample(&decoded, rate)?;
    if pcm.is_empty() {
        return Err(ClipError::Decode);
    }
    Ok(Decoded {
        pcm: pcm.into(),
        gain: 1.0,
        looping: false,
    })
}

fn pcm_codec(codec: symphonia::core::codecs::audio::AudioCodecId) -> bool {
    matches!(
        codec,
        CODEC_ID_PCM_U8
            | CODEC_ID_PCM_S16LE
            | CODEC_ID_PCM_S24LE
            | CODEC_ID_PCM_S32LE
            | CODEC_ID_PCM_F32LE
            | CODEC_ID_PCM_F64LE
    )
}

fn packets(
    format: &mut dyn FormatReader,
    mut decoder: Box<dyn AudioDecoder>,
    id: u32,
    rate: u32,
    max_frames: u64,
) -> Result<Vec<i16>, ClipError> {
    let mut decoded = Vec::new();
    let mut packet_pcm = Vec::<i16>::new();
    while let Some(packet) = format.next_packet().map_err(|_| ClipError::Decode)? {
        if packet.track_id != id {
            continue;
        }
        let audio = decoder.decode(&packet).map_err(|_| ClipError::Decode)?;
        if audio.spec().rate() != rate || !matches!(audio.num_planes(), 1 | 2) {
            return Err(ClipError::Decode);
        }
        if u64::try_from(decoded.len().saturating_add(audio.frames())).unwrap_or(u64::MAX) > max_frames {
            return Err(ClipError::TooLong);
        }
        audio.copy_to_vec_interleaved(&mut packet_pcm);
        decoded.extend(packet_pcm.chunks_exact(audio.num_planes()).map(downmix));
    }
    Ok(decoded)
}

fn mpeg_sync(bytes: &[u8]) -> bool {
    matches!(bytes, [0xff, flags, ..] if flags & 0xe0 == 0xe0)
}

fn frame_limit(rate: u32, limit: Duration) -> u64 {
    let rate = u64::from(rate);
    rate * limit.as_secs() + rate * u64::from(limit.subsec_nanos()) / 1_000_000_000
}

fn downmix(frame: &[i16]) -> i16 {
    match frame {
        [left, right] => i16::midpoint(*left, *right),
        [sample] => *sample,
        _ => 0,
    }
}

fn resample(input: &[i16], rate: u32) -> Result<Vec<i16>, ClipError> {
    let length = u64::try_from(input.len()).map_err(|_| ClipError::Decode)?;
    let final_count =
        usize::try_from(length * u64::from(OUTPUT_RATE) / u64::from(rate)).map_err(|_| ClipError::Decode)?;
    let normalized;
    let (mut input, rate) = match rate {
        16_000 | 22_050 | 24_000 | 48_000 => (input, rate),
        44_100 => {
            normalized = input.chunks(2).map(downmix).collect::<Vec<_>>();
            (normalized.as_slice(), 22_050)
        }
        rate if rate < OUTPUT_RATE => {
            // Upsample narrowband input straight to the speaker rate. No
            // intermediate 48 kHz buffer or downconversion is necessary.
            normalized = interpolate(input, rate, OUTPUT_RATE)?;
            (normalized.as_slice(), OUTPUT_RATE)
        }
        _ => {
            // Normalize rates outside the shared converter's input vocabulary.
            // Keep interpolation in integer PCM and use the shared anti-alias
            // filter for the final conversion into the speaker clock.
            normalized = interpolate(input, rate, 48_000)?;
            (normalized.as_slice(), 48_000)
        }
    };
    let mut converter = PcmResampler::new(
        &echo_contracts::wyoming::AudioFormat {
            rate,
            width: 2,
            channels: 1,
            extra: std::collections::BTreeMap::new(),
        },
        OUTPUT_RATE,
    )
    .map_err(|_| ClipError::Decode)?;
    let mut scratch = vec![0; converter.output_capacity()];
    let mut output = Vec::with_capacity(final_count);
    while !input.is_empty() {
        let step = converter.process(input, &mut scratch).map_err(|_| ClipError::Decode)?;
        output.extend_from_slice(&scratch[..step.written]);
        input = &input[step.consumed..];
    }
    loop {
        let written = converter.finish(&mut scratch).map_err(|_| ClipError::Decode)?;
        if written == 0 {
            break;
        }
        output.extend_from_slice(&scratch[..written]);
    }
    output.truncate(final_count);
    Ok(output)
}

fn interpolate(samples: &[i16], rate: u32, target: u32) -> Result<Vec<i16>, ClipError> {
    // Use u64 phase so long clips also work on ARMv7.
    let length = u64::try_from(samples.len()).map_err(|_| ClipError::Decode)?;
    let rate = u64::from(rate);
    let den = u64::from(target);
    let scale = i32::try_from(target).map_err(|_| ClipError::Decode)?;
    (0..(length * den).div_ceil(rate))
        .map(|sample| {
            let phase = sample * rate;
            let index = usize::try_from(phase / den).map_err(|_| ClipError::Decode)?;
            let weight = i32::try_from(phase % den).map_err(|_| ClipError::Decode)?;
            let left = i32::from(samples[index]);
            let right = samples.get(index + 1).map_or(left, |&sample| i32::from(sample));
            i16::try_from((left * (scale - weight) + right * weight) / scale).map_err(|_| ClipError::Decode)
        })
        .collect()
}
