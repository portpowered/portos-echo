//! The camera view's newest frame on disk (owner, 2026-12-08): Codex attaches
//! it to each hand-off of a realtime (v2) call while it is fresh, so the
//! runner sees the user without taking a camera snapshot. It is written
//! whole or not at all (a temporary file, then a rename), owner-only, inside
//! the bridge's private directory, and removed when the view stops. The
//! image never reaches a trace or a log.
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Where a call's view keeps its newest frame, once the private directory is known.
pub(super) fn path() -> Option<PathBuf> {
    crate::bridge_state::private_dir().map(|private| at(&private))
}

/// The frame's place inside a private directory.
pub(super) fn at(private: &Path) -> PathBuf {
    private.join("vision").join("latest.jpg")
}

/// One view's newest frame file, removed when the view drops it.
pub(super) struct Latest(Option<PathBuf>);

impl Latest {
    pub(super) fn new(path: Option<PathBuf>) -> Self {
        Self(path)
    }

    /// Replace the file with this JPEG; one that cannot be written leaves no
    /// older frame behind.
    pub(super) fn write(&self, jpeg: &[u8]) {
        if let Some(path) = &self.0
            && replace(path, jpeg).is_err()
        {
            self.remove();
        }
    }

    /// No frame on disk: the stream stopped.
    pub(super) fn remove(&self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(path.with_extension("jpg.tmp"));
        }
    }
}

impl Drop for Latest {
    fn drop(&mut self) {
        self.remove();
    }
}

fn replace(path: &Path, jpeg: &[u8]) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    crate::bridge_private::directory(directory)?;
    let temporary = path.with_extension("jpg.tmp");
    let mut options = OpenOptions::new();
    let mut file = crate::bridge_private::file(options.write(true).create(true).truncate(true)).open(&temporary)?;
    file.write_all(jpeg)?;
    drop(file);
    std::fs::rename(&temporary, path)
}
