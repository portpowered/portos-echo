//! Stream tar entries into the stage, one bounded buffer at a time.
use super::super::{EXPANDED_LIMIT, Error, FILE_LIMIT, extension, file_limit, relative};
use super::check_cancel;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::Path,
    sync::atomic::AtomicBool,
};

/// The large media types. Validation reads only their first bytes (a VRM's
/// `glTF` magic), so only those stay in memory; the rest go straight to disk.
const STREAMED: [&str; 3] = ["vrm", "webm", "mp4"];
const PREFIX: usize = 16;

/// Write every entry under `stage`, each file synced, and return what the
/// manifest validation reads: the whole of small files, a prefix of media.
/// A script asset of a streamed type larger than `PREFIX` therefore fails
/// its size check here, which is stricter than the catalog's own reread.
pub(super) fn entries(
    reader: &mut impl Read,
    stage: &Path,
    cancelled: &AtomicBool,
) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let mut archive = tar::Archive::new(reader);
    let mut files = BTreeMap::new();
    let mut total = 0_u64;
    for entry in archive.entries().map_err(|_| Error::Archive)?.raw(true) {
        check_cancel(cancelled)?;
        let mut entry = entry.map_err(|_| Error::Archive)?;
        let (path, size) = admit(&entry, &files, &mut total)?;
        let kept = write(&mut entry, &stage.join(&path), size, &path, cancelled)?;
        files.insert(path, kept);
    }
    Ok(files)
}

/// The entry's checked path and size, within every per-file and pack limit.
fn admit<R: Read>(
    entry: &tar::Entry<'_, R>,
    files: &BTreeMap<String, Vec<u8>>,
    total: &mut u64,
) -> Result<(String, u64), Error> {
    let kind = entry.header().entry_type();
    if kind.is_symlink() || kind.is_hard_link() {
        return Err(Error::Link);
    }
    if !kind.is_file() {
        return Err(Error::Entry);
    }
    let path = std::str::from_utf8(&entry.path_bytes())
        .map_err(|_| Error::Path)?
        .to_owned();
    relative(&path)?;
    let ext = extension(&path)?;
    if files.contains_key(&path) {
        return Err(Error::Duplicate);
    }
    if files.len() == FILE_LIMIT {
        return Err(Error::Count);
    }
    let size = entry.size();
    if size > file_limit(ext) {
        return Err(match ext {
            "vrm" => Error::Model,
            "webm" | "mp4" => Error::Clip,
            _ => Error::Size,
        });
    }
    *total = total.checked_add(size).ok_or(Error::Size)?;
    if *total > EXPANDED_LIMIT {
        return Err(Error::Size);
    }
    Ok((path, size))
}

/// Copy one entry to a new file at `destination` and sync it.
fn write(
    entry: &mut impl Read,
    destination: &Path,
    size: u64,
    path: &str,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, Error> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|_| Error::Storage)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|_| Error::Storage)?;
    let streamed = extension(path).is_ok_and(|ext| STREAMED.contains(&ext));
    let mut kept = Vec::new();
    let mut buffer = vec![0_u8; 65_536];
    let mut count = 0_u64;
    loop {
        check_cancel(cancelled)?;
        let read = entry.read(&mut buffer).map_err(|_| Error::Archive)?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        file.write_all(chunk).map_err(|_| Error::Storage)?;
        let room = if streamed {
            PREFIX.saturating_sub(kept.len())
        } else {
            read
        };
        kept.extend_from_slice(&chunk[..room.min(read)]);
        count += read as u64;
    }
    if count != size {
        return Err(Error::Archive);
    }
    file.sync_all().map_err(|_| Error::Storage)?;
    Ok(kept)
}
