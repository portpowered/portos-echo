//! The built-in alarm uses the same WAV intake as any other media file.
use std::{io::Write, os::fd::AsRawFd, path::Path};

pub const FILE: &str = "echo-alarm.wav";

/// # Errors
/// The media folder is unavailable, or the alarm file cannot be written.
pub fn prepare(home: &Path) -> Result<(), &'static str> {
    use crate::bridge_notes::notes_files as files;
    let root = files::root_named(home, "media", true)?.ok_or("media unavailable")?;
    if files::existing(&root, FILE)?.is_some() {
        return Ok(());
    }
    let anchored = format!("/proc/self/fd/{}", root.as_raw_fd());
    let mut staged = tempfile::NamedTempFile::new_in(&anchored).map_err(|_| "alarm staging")?;
    staged.write_all(&wav(&samples(), 24_000)).map_err(|_| "alarm write")?;
    staged.as_file().sync_all().map_err(|_| "alarm sync")?;
    staged
        .persist_noclobber(Path::new(&anchored).join(FILE))
        .map_err(|_| "alarm publish")?;
    Ok(())
}

pub(super) fn samples() -> Vec<i16> {
    (0_u16..24_000)
        .map(|sample| {
            if sample >= 12_000 {
                return 0;
            }
            let phase = std::f32::consts::TAU * f32::from(sample) / 24_000.0;
            super::mixer::pcm16(3200.0 * ((880.0 * phase).sin() + (1320.0 * phase).sin()))
        })
        .collect()
}

pub(super) fn wav(pcm: &[i16], rate: u32) -> Vec<u8> {
    let size = u32::try_from(pcm.len()).unwrap_or_default() * 2;
    let mut bytes = Vec::with_capacity(44 + pcm.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 0, 1, 0]);
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&[2, 0, 16, 0]);
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    bytes.extend(pcm.iter().flat_map(|sample| sample.to_le_bytes()));
    bytes
}
