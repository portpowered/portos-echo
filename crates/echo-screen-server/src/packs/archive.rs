mod durable;
mod extract;
#[cfg(test)]
mod tests;

use super::{EXPANDED_LIMIT, Error, MIB, TRANSFER_LIMIT, manifest};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) use durable::sweep;

// Includes tar headers and padding, so metadata cannot turn a small payload into
// an unbounded decompression job. Raw entries reject extension metadata outright.
const TAR_LIMIT: u64 = EXPANDED_LIMIT + MIB;

/// The temporary entries an install makes under the pack root. A core killed
/// mid-install leaves them behind; `sweep` removes them when the worker starts.
pub(super) const STAGE: &str = ".pack-stage-";
pub(super) const DOWNLOAD: &str = ".pack-download-";
const PIN: &str = ".pack-pin-";

pub(super) struct Prepared {
    stage: tempfile::TempDir,
    pub manifest: manifest::Manifest,
    digest: String,
    /// The identity was already installed with exactly these bytes.
    unchanged: bool,
}

pub(super) fn prepare(
    root: &Path,
    compressed: &Path,
    digest: &str,
    cancelled: &Arc<AtomicBool>,
) -> Result<Prepared, Error> {
    verify(compressed, digest, cancelled)?;
    let input = std::fs::File::open(compressed).map_err(|_| Error::Storage)?;
    let mut decoded = GzDecoder::new(input).take(TAR_LIMIT + 1);
    // Entries stream straight into the stage, so a 48 MiB model never sits in
    // memory. A refused archive drops the whole stage with its partial files.
    let stage = tempfile::Builder::new()
        .prefix(STAGE)
        .tempdir_in(root)
        .map_err(|_| Error::Storage)?;
    let files = extract::entries(&mut decoded, stage.path(), cancelled)?;
    // Drain to verify gzip CRC/trailer and reject excessive padding/decompression.
    std::io::copy(&mut decoded, &mut std::io::sink()).map_err(|_| Error::Archive)?;
    if decoded.limit() == 0 {
        return Err(Error::Size);
    }
    let manifest = manifest::parse(&files)?;
    check_cancel(cancelled)?;
    // Every file was synced as it was written; now its directory entries.
    durable::sync_tree(stage.path())?;
    // Compare with an installed copy here, off the async runtime: publication
    // runs under the core lock and must stay short.
    let installed = root.join(format!("{}@{}", manifest.name, manifest.version));
    let unchanged = durable::same_tree(stage.path(), &installed, cancelled)?;
    Ok(Prepared {
        stage,
        manifest,
        digest: digest.to_ascii_lowercase(),
        unchanged,
    })
}

fn verify(path: &Path, digest: &str, cancelled: &AtomicBool) -> Result<(), Error> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Digest);
    }
    let mut input = std::fs::File::open(path)
        .map_err(|_| Error::Storage)?
        .take(TRANSFER_LIMIT + 1);
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 16_384];
    loop {
        check_cancel(cancelled)?;
        let count = input.read(&mut buffer).map_err(|_| Error::Storage)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    if input.limit() == 0 {
        return Err(Error::Transfer);
    }
    let actual = hash.finalize();
    if !actual
        .iter()
        .zip(digest.as_bytes().as_chunks::<2>().0)
        .all(|(byte, pair)| {
            let value = |b: u8| char::from(b).to_digit(16).unwrap_or(256);
            u32::from(*byte) == value(pair[0]) * 16 + value(pair[1])
        })
    {
        return Err(Error::Digest);
    }
    Ok(())
}

/// What the pin marker beside an installed identity says.
#[derive(PartialEq)]
enum Pin {
    Same,
    Absent,
    Other,
}

impl Prepared {
    pub fn identity(&self) -> String {
        format!("{}@{}", self.manifest.name, self.manifest.version)
    }

    /// Called only by the lifetime/auth publication owner, after blocking work.
    /// Returns whether the installed tree changed.
    pub fn publish(self, root: &Path, cancelled: &AtomicBool) -> Result<(String, bool), Error> {
        check_cancel(cancelled)?;
        let id = self.identity();
        let destination = root.join(&id);
        let marker = root.join(format!(".{id}.sha256"));
        if std::fs::symlink_metadata(&destination).is_ok() {
            return self.reinstall(root, &id, &marker).map(|changed| (id, changed));
        }
        // The single owner serializes publication. No partial extracted tree is
        // ever an installed identity: the stage's files and directories are
        // synced before the rename, and the marker is written last.
        std::fs::rename(self.stage.path(), &destination).map_err(|_| Error::Storage)?;
        durable::sync_dir(root)?;
        self.write_pin(root, &marker)?;
        Ok((id, true))
    }

    /// The identity is already installed. A same-pin tree whose bytes differ
    /// from the archive (a power cut truncated a file) is replaced; a tree
    /// with no marker (a cut before the marker) is adopted only when it
    /// already holds these bytes. One that appeared after `prepare` compared
    /// trees counts as different.
    fn reinstall(self, root: &Path, id: &str, marker: &Path) -> Result<bool, Error> {
        let pin = pin(marker, &self.digest);
        let destination = root.join(id);
        if pin == Pin::Other || !durable::is_directory(&destination) {
            return Err(Error::Conflict);
        }
        if self.unchanged {
            if pin == Pin::Absent {
                self.write_pin(root, marker)?;
            }
            return Ok(false);
        }
        if pin == Pin::Absent {
            return Err(Error::Conflict);
        }
        durable::replace(root, id, self.stage.path())?;
        Ok(true)
    }

    fn write_pin(&self, root: &Path, marker: &Path) -> Result<(), Error> {
        let mut pin = tempfile::Builder::new()
            .prefix(PIN)
            .tempfile_in(root)
            .map_err(|_| Error::Storage)?;
        std::io::Write::write_all(&mut pin, self.digest.as_bytes()).map_err(|_| Error::Storage)?;
        pin.as_file().sync_all().map_err(|_| Error::Storage)?;
        pin.persist(marker).map_err(|_| Error::Storage)?;
        durable::sync_dir(root)
    }
}

pub(super) fn discard(root: &Path, id: &str) {
    // The same serial installer owns publication and any rollback. A rename
    // first removes the whole pack from view before its files are reclaimed.
    if let Ok(staging) = tempfile::Builder::new().prefix(STAGE).tempdir_in(root)
        && std::fs::rename(root.join(id), staging.path().join(id)).is_ok()
    {
        let _ = std::fs::remove_file(root.join(format!(".{id}.sha256")));
    }
}

fn pin(marker: &Path, digest: &str) -> Pin {
    let metadata = match std::fs::symlink_metadata(marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Pin::Absent,
        Err(_) => return Pin::Other,
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() != 64 {
        return Pin::Other;
    }
    let mut bytes = String::new();
    let same = std::fs::File::open(marker)
        .and_then(|file| file.take(65).read_to_string(&mut bytes))
        .is_ok()
        && bytes == digest;
    if same { Pin::Same } else { Pin::Other }
}

fn check_cancel(cancelled: &AtomicBool) -> Result<(), Error> {
    if cancelled.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
