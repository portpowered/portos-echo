//! Owner-only, atomic reads and writes of state sets. Only regular files are
//! copied; links, devices and oversized files are never followed or read.
use super::layout::{Entry, Layout};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Relative key to file bytes. Holding a set in memory keeps a copy bounded.
pub(crate) type Set = BTreeMap<String, Vec<u8>>;

const FILE_LIMIT: u64 = 1 << 20;
const TREE_FILES: usize = 512;
const TREE_DEPTH: usize = 4;
/// The latest set plus this many dated generations.
pub(crate) const GENERATIONS: usize = 2;

pub(crate) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The bytes of a regular file, `None` when nothing is there.
///
/// # Errors
/// The path is not a regular file or cannot be read.
pub fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > FILE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::read(path).map(Some)
}

/// Reject redirected paths below a state directory the caller already owns.
pub(super) fn check_parents(root: &Path, path: &Path) -> io::Result<()> {
    for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
        match fs::symlink_metadata(dir) {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Every regular file below `root`, keyed by its `/`-separated relative path.
pub(crate) fn read_tree(root: &Path) -> io::Result<Option<Set>> {
    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let mut files = Set::new();
    walk(root, "", 0, &mut files)?;
    Ok(Some(files))
}

fn walk(directory: &Path, prefix: &str, depth: usize, files: &mut Set) -> io::Result<()> {
    if depth > TREE_DEPTH {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = child
            .file_name()
            .into_string()
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if name.starts_with(".tmp-") {
            continue;
        }
        let key = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let kind = child.file_type()?;
        if kind.is_dir() {
            walk(&child.path(), &key, depth + 1, files)?;
        } else if kind.is_file() {
            if files.len() >= TREE_FILES {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let bytes = read_file(&child.path())?.ok_or(io::ErrorKind::NotFound)?;
            files.insert(key, bytes);
        }
    }
    Ok(())
}

/// The files one entry holds when read from `root/<key>`.
pub(crate) fn read_entry(root: &Path, key: &str, entry: &Entry) -> io::Result<Option<Set>> {
    let path = root.join(key);
    if entry.item.directory() {
        return Ok(read_tree(&path)?.map(|tree| {
            tree.into_iter()
                .map(|(name, bytes)| (format!("{key}/{name}"), bytes))
                .collect()
        }));
    }
    Ok(read_file(&path)?.map(|bytes| Set::from([(key.to_owned(), bytes)])))
}

/// The live files of one entry, keyed as a set holds them.
pub(crate) fn read_live(entry: &Entry) -> io::Result<Option<Set>> {
    let parent = match entry.live.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let name = entry
        .live
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(read_entry(parent, name, entry)?.map(|files| {
        files
            .into_iter()
            .map(|(file, bytes)| (format!("{}{}", entry.key, &file[name.len()..]), bytes))
            .collect()
    }))
}

/// Where a file a set holds for this entry lives on disk.
pub(crate) fn live_path(entry: &Entry, name: &str) -> PathBuf {
    match name
        .strip_prefix(entry.key.as_str())
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(rest) => entry.live.join(rest),
        None => entry.live.clone(),
    }
}

/// Only the layout's items: anything else in a set directory is ignored.
pub(crate) fn read_set(root: &Path, layout: &Layout) -> io::Result<Set> {
    let mut set = Set::new();
    for entry in &layout.entries {
        if let Some(files) = read_entry(root, &entry.key, entry)? {
            set.extend(files);
        }
    }
    Ok(set)
}

/// Whether `name` in a set belongs to this entry.
pub(crate) fn owns(entry: &Entry, name: &str) -> bool {
    name == entry.key
        || (entry.item.directory()
            && name
                .strip_prefix(entry.key.as_str())
                .is_some_and(|rest| rest.starts_with('/')))
}

/// The part of `set` one entry owns.
pub(crate) fn part<'a>(set: &'a Set, entry: &'a Entry) -> impl Iterator<Item = (&'a String, &'a Vec<u8>)> {
    set.iter().filter(move |(name, _)| owns(entry, name))
}

/// A digest over one entry's names and contents, `None` when the set lacks it.
pub(crate) fn part_digest(set: &Set, entry: &Entry) -> Option<[u8; 32]> {
    let mut hasher = Sha256::new();
    let mut any = false;
    for (name, bytes) in part(set, entry) {
        any = true;
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(digest(bytes));
    }
    any.then(|| hasher.finalize().into())
}

pub(crate) fn directory(path: &Path) -> io::Result<()> {
    crate::bridge_private::directory(path)
}

/// A step of [`write_atomic_staged`]. A caller that also syncs the directory
/// reports [`Stage::DirectorySync`] itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Create,
    Write,
    FileSync,
    Rename,
    DirectorySync,
}

/// Write a temp file beside `path` with `mode`, flush it, then rename it into place.
/// This is echo-bridge's one path-based atomic write; `bridge_notes::notes_files::replace`
/// is the one for a directory held open by descriptor.
///
/// # Errors
/// The temp file cannot be written, synced or renamed.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    write_atomic_staged(path, bytes, mode, |_| Ok(())).map(drop)
}

/// [`write_atomic`], running `check` before each step so a test can fail any
/// one of them. Returns the renamed file, still open, for a caller that syncs
/// the directory next. A failure removes the temp file; a temp name that
/// already exists fails with `AlreadyExists` and is removed too.
///
/// # Errors
/// `check` fails a step, or the temp file cannot be written, synced or renamed.
pub fn write_atomic_staged(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    mut check: impl FnMut(Stage) -> io::Result<()>,
) -> io::Result<fs::File> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    directory(parent)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_string_lossy();
    let temp = parent.join(format!(".{name}.tmp-{}", std::process::id()));
    check(Stage::Create)?;
    let result = (|| {
        let mut file = crate::bridge_private::file(fs::OpenOptions::new().write(true).create_new(true)).open(&temp)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        check(Stage::Write)?;
        file.write_all(bytes)?;
        check(Stage::FileSync)?;
        file.sync_all()?;
        check(Stage::Rename)?;
        fs::rename(&temp, path).map(|()| file)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Write a whole set under a fresh directory; files 0600, directories 0700.
pub(crate) fn write_set(root: &Path, set: &Set) -> io::Result<()> {
    directory(root)?;
    for (name, bytes) in set {
        write_atomic(&root.join(name), bytes, 0o600)?;
    }
    Ok(())
}

/// Replace `last-good/current` with `set`: the old current becomes a dated
/// generation, and generations beyond [`GENERATIONS`] are removed.
pub(crate) fn publish(last_good: &Path, set: &Set, now: SystemTime) -> io::Result<()> {
    directory(last_good)?;
    sweep_temporaries(last_good)?;
    let temp = last_good.join(format!(".tmp-{}", std::process::id()));
    write_set(&temp, set)?;
    let current = last_good.join("current");
    if current.exists() {
        fs::rename(&current, free_name(last_good, &stamp(now)))?;
    }
    fs::rename(&temp, &current)?;
    let mut generations = generations(last_good)?;
    while generations.len() > GENERATIONS {
        fs::remove_dir_all(last_good.join(generations.remove(0)))?;
    }
    Ok(())
}

fn sweep_temporaries(root: &Path) -> io::Result<()> {
    for child in fs::read_dir(root)? {
        let child = child?;
        if child.file_name().to_string_lossy().starts_with(".tmp-") && child.file_type()?.is_dir() {
            fs::remove_dir_all(child.path())?;
        }
    }
    Ok(())
}

/// Dated generations, oldest first. Their names sort by time.
pub(crate) fn generations(last_good: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    match fs::read_dir(last_good) {
        Ok(children) => {
            for child in children {
                let name = child?.file_name().to_string_lossy().into_owned();
                if name.starts_with(|c: char| c.is_ascii_digit()) {
                    names.push(name);
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    names.sort();
    Ok(names)
}

fn free_name(root: &Path, stamp: &str) -> PathBuf {
    let mut candidate = root.join(stamp);
    let mut suffix = 1;
    while candidate.exists() {
        candidate = root.join(format!("{stamp}-{suffix}"));
        suffix += 1;
    }
    candidate
}

/// Keep a rejected live file beside itself as `<name>.rejected-<stamp>`.
pub(crate) fn keep_rejected(path: &Path, bytes: &[u8], now: SystemTime) -> io::Result<()> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_string_lossy();
    let parent = path.parent().unwrap_or(Path::new("."));
    let target = free_name(parent, &format!("{name}.rejected-{}", stamp(now)));
    write_atomic(&target, bytes, 0o600)
}

/// When run as root, give `path` and everything below it to the owner of the
/// private directory, so the bridge user keeps reading its own state.
pub(crate) fn adopt(path: &Path, private: &Path) -> io::Result<()> {
    if !rustix::process::geteuid().is_root() {
        return Ok(());
    }
    let owner = fs::metadata(private)?;
    chown_tree(path, owner.uid(), owner.gid(), 0)
}

fn chown_tree(path: &Path, uid: u32, gid: u32, depth: usize) -> io::Result<()> {
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))?;
    if depth <= TREE_DEPTH + 2 && fs::symlink_metadata(path)?.is_dir() {
        for child in fs::read_dir(path)? {
            chown_tree(&child?.path(), uid, gid, depth + 1)?;
        }
    }
    Ok(())
}

/// `YYYYmmddTHHMMSSZ` in UTC.
pub(crate) fn stamp(time: SystemTime) -> String {
    let (date, clock) = civil(time);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        date.0, date.1, date.2, clock.0, clock.1, clock.2
    )
}

/// `YYYY-mm-ddTHH:MM:SSZ` in UTC, for listings.
pub(crate) fn display_time(time: SystemTime) -> String {
    let (date, clock) = civil(time);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        date.0, date.1, date.2, clock.0, clock.1, clock.2
    )
}

fn civil(time: SystemTime) -> ((i64, u32, u32), (u64, u64, u64)) {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let days = i64::try_from(seconds / 86_400).unwrap_or(0);
    let rest = seconds % 86_400;
    // Howard Hinnant's days-to-civil conversion.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = u32::try_from(day_of_year - (153 * shifted + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if shifted < 10 { shifted + 3 } else { shifted - 9 }).unwrap_or(1);
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    ((year, month, day), (rest / 3600, rest % 3600 / 60, rest % 60))
}
