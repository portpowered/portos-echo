//! Durable publication helpers: directory syncs, a byte compare of an
//! installed tree against a fresh stage, a same-pin repair and a startup sweep.
use super::super::{Error, FILE_LIMIT};
use super::{DOWNLOAD, PIN, STAGE, check_cancel};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

/// Sync a directory, so the names created or renamed in it survive a power cut.
pub(super) fn sync_dir(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| Error::Storage)?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Sync every directory under `root` and `root` itself.
pub(super) fn sync_tree(root: &Path) -> Result<(), Error> {
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|_| Error::Storage)? {
            let entry = entry.map_err(|_| Error::Storage)?;
            if entry.file_type().map_err(|_| Error::Storage)?.is_dir() {
                pending.push(entry.path());
            }
        }
        sync_dir(&directory)?;
    }
    Ok(())
}

pub(super) fn is_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

/// Whether `installed` holds exactly the regular files of `stage`, byte for
/// byte. Sizes are compared first, so a truncated file costs no read. A
/// missing, unreadable or oversized installed tree is simply not the same.
pub(super) fn same_tree(stage: &Path, installed: &Path, cancelled: &AtomicBool) -> Result<bool, Error> {
    let wanted = files(stage).map_err(|_| Error::Storage)?.ok_or(Error::Storage)?;
    let Ok(Some(found)) = files(installed) else {
        return Ok(false);
    };
    if wanted != found {
        return Ok(false);
    }
    for name in wanted.keys() {
        if !same_bytes(&stage.join(name), &installed.join(name), cancelled)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Every regular file under `root` by relative path and size. `None` when the
/// tree holds a link or anything but files and directories, or too many files.
fn files(root: &Path) -> std::io::Result<Option<BTreeMap<PathBuf, u64>>> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                pending.push(path);
            } else if meta.is_file() && found.len() < FILE_LIMIT {
                let name = path.strip_prefix(root).map_err(std::io::Error::other)?.to_owned();
                found.insert(name, meta.len());
            } else {
                return Ok(None);
            }
        }
    }
    Ok(Some(found))
}

fn same_bytes(left: &Path, right: &Path, cancelled: &AtomicBool) -> Result<bool, Error> {
    let mut left = fs::File::open(left).map_err(|_| Error::Storage)?;
    let Ok(mut right) = fs::File::open(right) else {
        return Ok(false);
    };
    let mut ours = vec![0_u8; 65_536];
    let mut theirs = vec![0_u8; 65_536];
    loop {
        check_cancel(cancelled)?;
        let count = left.read(&mut ours).map_err(|_| Error::Storage)?;
        if count == 0 {
            // Sizes matched; the installed copy must end here too.
            return Ok(right.read(&mut theirs[..1]).is_ok_and(|extra| extra == 0));
        }
        if right.read_exact(&mut theirs[..count]).is_err() || ours[..count] != theirs[..count] {
            return Ok(false);
        }
    }
}

/// Swap the installed tree `id` for `stage`. The old tree moves into a temp
/// directory first, so a cut between the renames leaves no identity (the next
/// install publishes afresh), never a mix of the two trees.
pub(super) fn replace(root: &Path, id: &str, stage: &Path) -> Result<(), Error> {
    let trash = tempfile::Builder::new()
        .prefix(STAGE)
        .tempdir_in(root)
        .map_err(|_| Error::Storage)?;
    let destination = root.join(id);
    fs::rename(&destination, trash.path().join(id)).map_err(|_| Error::Storage)?;
    if fs::rename(stage, &destination).is_err() {
        let _ = fs::rename(trash.path().join(id), &destination);
        return Err(Error::Storage);
    }
    sync_dir(root)
}

/// Remove the temp entries a killed install left under `root`: up to a whole
/// stage and download, about 130 MiB. Pin markers (`.{id}.sha256`) always
/// hold an `@` and a `.`, which no temp name does, so they are never swept.
pub(in crate::packs) fn sweep(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(temporary) {
            continue;
        }
        let path = entry.path();
        let _ = match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(error) => Err(error),
        };
    }
}

fn temporary(name: &str) -> bool {
    [STAGE, DOWNLOAD, PIN].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    })
}
