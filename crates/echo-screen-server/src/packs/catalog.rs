//! Revalidate editable local data; serving consumes these exact validated bytes.
use super::{EXPANDED_LIMIT, Error, FILE_LIMIT, extension, file_limit, manifest, relative};
use std::{collections::BTreeMap, fs, io::Read, path::Path};

pub(super) fn read(root: &Path, id: &str) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Err(Error::Path);
    }
    directory(root)?;
    let root = root.canonicalize().map_err(|_| Error::Storage)?;
    let pack = root.join(id);
    directory(&pack)?;
    if !pack.canonicalize().map_err(|_| Error::Storage)?.starts_with(&root) {
        return Err(Error::Path);
    }
    let files = contents(&pack)?;
    let manifest = manifest::parse(&files)?;
    if id != manifest.name && id != format!("{}@{}", manifest.name, manifest.version) {
        return Err(Error::Manifest);
    }
    Ok(files)
}

fn directory(path: &Path) -> Result<(), Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Storage)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::Path);
    }
    Ok(())
}

fn contents(pack: &Path) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let mut pending = vec![pack.to_owned()];
    let mut files = BTreeMap::new();
    let mut remaining = EXPANDED_LIMIT;
    while let Some(dir) = pending.pop() {
        directory(&dir)?;
        for entry in fs::read_dir(dir).map_err(|_| Error::Storage)? {
            let path = entry.map_err(|_| Error::Storage)?.path();
            let name = path.strip_prefix(pack).map_err(|_| Error::Path)?;
            let name = name.to_str().ok_or(Error::Path)?;
            relative(name)?;
            let meta = fs::symlink_metadata(&path).map_err(|_| Error::Storage)?;
            if meta.file_type().is_symlink() {
                return Err(Error::Link);
            }
            if !path.canonicalize().map_err(|_| Error::Storage)?.starts_with(pack) {
                return Err(Error::Path);
            }
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            if files.len() == FILE_LIMIT {
                return Err(Error::Count);
            }
            let ext = extension(name)?;
            let cap = file_limit(ext).min(remaining);
            let bytes = regular(&path, pack, cap)?;
            remaining = remaining.checked_sub(bytes.len() as u64).ok_or(Error::Size)?;
            files.insert(name.to_owned(), bytes);
        }
    }
    Ok(files)
}

fn regular(path: &Path, pack: &Path, cap: u64) -> Result<Vec<u8>, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Storage)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(Error::Entry);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(Error::Link);
        }
    }
    if meta.len() > cap {
        return Err(Error::Size);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Linux/Android UAPI O_NOFOLLOW | O_NONBLOCK. Prevent a concurrent
        // replacement with a symlink or FIFO from escaping or blocking open.
        options.custom_flags(0x0002_0000 | 0x0000_0800);
    }
    let file = options.open(path).map_err(|_| Error::Storage)?;
    admitted_file(&file, pack)?;
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes).map_err(|_| Error::Storage)?;
    if bytes.len() as u64 > cap {
        return Err(Error::Size);
    }
    Ok(bytes)
}

fn admitted_file(file: &fs::File, pack: &Path) -> Result<(), Error> {
    let meta = file.metadata().map_err(|_| Error::Storage)?;
    if !meta.is_file() {
        return Err(Error::Entry);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
        if meta.nlink() != 1 {
            return Err(Error::Link);
        }
        // Check the opened descriptor, so swapping an ancestor between path
        // validation and open cannot cause bytes outside this pack to be read.
        let opened = fs::canonicalize(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|_| Error::Storage)?;
        if !opened.starts_with(pack) {
            return Err(Error::Path);
        }
    }
    Ok(())
}

// Include content and file identity: a touch/replacement of identical bytes is
// an edit too. Only bounded, validated regular files participate in the digest.
pub(super) fn fingerprint(root: &Path, id: &str, files: &BTreeMap<String, Vec<u8>>) -> Result<[u8; 32], Error> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for (name, bytes) in files {
        let meta = fs::symlink_metadata(root.join(id).join(name)).map_err(|_| Error::Storage)?;
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
        if let Ok(time) = meta.modified().and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .map_err(std::io::Error::other)
        }) {
            digest.update(time.as_nanos().to_le_bytes());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            digest.update(meta.dev().to_le_bytes());
            digest.update(meta.ino().to_le_bytes());
            digest.update(meta.ctime().to_le_bytes());
            digest.update(meta.ctime_nsec().to_le_bytes());
        }
    }
    Ok(digest.finalize().into())
}

/// Entries one stamp may visit; a larger tree is scanned in full instead.
const STAMP_LIMIT: usize = 4096;

/// Identify everything under the pack root by name, kind, size and file
/// identity, without opening a file. Any edit `fingerprint` reports changes
/// this value too, so an unchanged stamp means a new scan would say the same.
/// Dot entries at the root are skipped as `view::scan` skips them: a growing
/// download or stage must not trigger a scan on every watcher tick. Dot
/// entries inside a pack still count, since the scan reads those.
pub(super) fn stamp(root: &Path) -> Result<[u8; 32], Error> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    let mut pending = vec![root.to_owned()];
    let mut seen = 0_usize;
    while let Some(dir) = pending.pop() {
        let mut paths = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|_| Error::Storage)?;
                    if dir == root && entry.file_name().as_encoded_bytes().starts_with(b".") {
                        continue;
                    }
                    paths.push(entry.path());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && dir == root => {}
            Err(_) => return Err(Error::Storage),
        }
        paths.sort();
        seen = seen.checked_add(paths.len()).ok_or(Error::Count)?;
        if seen > STAMP_LIMIT {
            return Err(Error::Count);
        }
        for path in paths {
            let meta = fs::symlink_metadata(&path).map_err(|_| Error::Storage)?;
            let name = path.as_os_str().as_encoded_bytes();
            digest.update((name.len() as u64).to_le_bytes());
            digest.update(name);
            identity(&mut digest, &meta);
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(digest.finalize().into())
}

fn identity(digest: &mut sha2::Sha256, meta: &fs::Metadata) {
    use sha2::Digest;
    digest.update([u8::from(meta.is_dir()), u8::from(meta.is_file())]);
    digest.update(meta.len().to_le_bytes());
    if let Ok(time) = meta.modified().and_then(|time| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map_err(std::io::Error::other)
    }) {
        digest.update(time.as_nanos().to_le_bytes());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        digest.update(meta.dev().to_le_bytes());
        digest.update(meta.ino().to_le_bytes());
        digest.update(meta.ctime().to_le_bytes());
        digest.update(meta.ctime_nsec().to_le_bytes());
    }
}
