//! The device wake clip: an option value, validated by `wake_clip.py` when options are parsed.
//! The device driver plays it.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub const INVALID_CLIP: &str = "device: invalid wake clip; expected 16-bit PCM mono WAV at 16000 or 48000 Hz, 0.5-10 s";

pub struct Clip {
    bytes: Vec<u8>,
    pub metadata: serde_json::Value,
}

impl Clip {
    /// Validates the clip and keeps a snapshot of its PCM. The helper reads the repository's
    /// worktrees from this crate's directory.
    /// # Errors
    /// The helper fails or the clip is not a supported WAV.
    #[allow(clippy::disallowed_methods, reason = "Existing host time")]
    pub fn load(path: &str, python: &str) -> Result<Self, String> {
        let output = crate::run_command::controlled(
            Path::new(python),
            &[
                "-c".into(),
                include_str!("wake_clip.py").into(),
                path.into(),
                env!("CARGO_MANIFEST_DIR").into(),
            ],
            std::time::Instant::now() + std::time::Duration::from_secs(5),
            None,
        )
        .map_err(|_| INVALID_CLIP)?;
        let split = output.iter().position(|b| *b == b'\n').ok_or(INVALID_CLIP)?;
        let metadata = serde_json::from_slice(&output[..split]).map_err(|_| INVALID_CLIP)?;
        Ok(Self {
            bytes: output[split + 1..].to_vec(),
            metadata,
        })
    }

    /// # Errors
    /// The staged file cannot be written.
    pub fn stage(&self, root: &Path) -> Result<PathBuf, String> {
        let path = root.join("configured.private/wake.wav");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)
            .and_then(|mut file| file.write_all(&self.bytes))
            .map_err(|_| "device: cannot stage wake clip")?;
        Ok(path)
    }

    #[must_use]
    pub fn source(&self) -> serde_json::Value {
        serde_json::json!({"kind":"wake_clip","sha256":self.metadata["sha256"]})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_clip_staging_uses_snapshot_instead_of_caller_or_previous_copy() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("configured.private")).unwrap();
        let clip = Clip {
            bytes: b"validated snapshot".to_vec(),
            metadata: serde_json::json!({}),
        };
        let path = clip.stage(root.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"validated snapshot");
        std::fs::write(&path, b"changed staging file").unwrap();
        clip.stage(root.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"validated snapshot");
    }
}
