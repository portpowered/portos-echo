//! The device role's own state directory, `device-state` under the A2 root,
//! prepared as root before the launcher drops to the device uid.
//!
//! The embedded satellite keeps its state (volumes, wake word, pairing keys,
//! screen home, arbitration) in `HASSMIC_STATE`, which defaults to the fork's
//! `/data/local/hassmic/state`. A2 does not own that directory: uninstall
//! neither keeps nor purges it with A2's data. So the launcher gives the device
//! role `device-state`, owned by the device uid with mode 0700, and names it in
//! `HASSMIC_STATE`.
//!
//! When `device-state` is absent, or empty while the fork's state exists, the
//! fork's state is copied in once, with its modes, so the volume and wake
//! choices carry over. The original stays for a rollback to the fork. Only
//! directories and singly linked regular files the device uid owns are copied,
//! within bounds; links, dot names and anything else are skipped. The copy is
//! staged under a reserved name and renamed into place, so an interrupted copy
//! starts over at the next launch and existing A2 state is never overwritten.
use echo_boot::layout;
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{
        AtFlags, Dir, FileType, Mode, OFlags, RawMode, fchmod, fchown, fstat, mkdirat, openat, renameat, statat,
        unlinkat,
    },
    io::Errno,
    path::Arg,
    process::{Gid, Uid},
};
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, &'static str>;

/// The fork's state directory, the satellite's built-in default.
pub(super) const FORK: &str = "/data/local/hassmic/state";
const STAGING: &CStr = c".device-state.migrating";
/// `mww/<model>/<file>` is the deepest state the satellite writes.
const DEPTH: usize = 4;
const FILE_BYTES: u64 = 16 << 20;
const TOTAL_BYTES: u64 = 64 << 20;
const TOTAL_FILES: usize = 1024;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// What one migration carried over from the fork.
#[derive(Debug, Default, PartialEq, Eq)]
struct Copied {
    files: usize,
    bytes: u64,
    skipped: usize,
}

/// The `HASSMIC_STATE` for the device role. A failure is logged and keeps the
/// fork's directory for this launch, as before A2 had its own; the next launch
/// tries again.
pub(super) fn select(root: &Path, fork: &Path, owner: (u32, u32)) -> PathBuf {
    let (line, state) = match prepare(root, fork, owner) {
        Ok(None) => (None, root.join(layout::DEVICE_STATE)),
        Ok(Some(copied)) => (
            Some(format!(
                "device state created: files={} bytes={} skipped={}",
                copied.files, copied.bytes, copied.skipped
            )),
            root.join(layout::DEVICE_STATE),
        ),
        Err(error) => (
            Some(format!("device state unavailable, using the fork's: {error}")),
            fork.to_path_buf(),
        ),
    };
    if let Some(line) = line {
        let _ = writeln!(std::io::stderr(), "echo-bridge boot: {line}");
    }
    state
}

/// Make sure `root/device-state` exists and is safe. Returns what was copied
/// when it was created now, or `None` when it already held state.
fn prepare(root: &Path, fork: &Path, owner: (u32, u32)) -> Result<Option<Copied>> {
    let root = rustix::fs::open(root, DIRECTORY, Mode::empty()).map_err(|_| "open install root")?;
    let source = match openat(&root, layout::DEVICE_STATE, DIRECTORY, Mode::empty()) {
        Ok(existing) => {
            let meta = fstat(&existing).map_err(|_| "inspect device state")?;
            if (meta.st_uid, meta.st_gid) != owner || meta.st_mode & 0o7777 != 0o700 {
                return Err("unsafe device state directory");
            }
            if !is_empty(&existing)? {
                return Ok(None);
            }
            let Some(source) = open_fork(fork, owner)? else {
                return Ok(None);
            };
            unlinkat(&root, layout::DEVICE_STATE, AtFlags::REMOVEDIR).map_err(|_| "replace empty device state")?;
            Some(source)
        }
        Err(Errno::NOENT) => open_fork(fork, owner)?,
        Err(_) => return Err("unsafe device state directory"),
    };
    remove(&root, STAGING, DEPTH + 1)?;
    let staged = directory(&root, STAGING, owner, 0o700)?;
    let mut copied = Copied::default();
    if let Some(source) = &source {
        copy_tree(source, &staged, owner, DEPTH, &mut copied)?;
    }
    rustix::fs::fsync(&staged).map_err(|_| "sync device state")?;
    renameat(&root, STAGING, &root, layout::DEVICE_STATE).map_err(|_| "publish device state")?;
    rustix::fs::fsync(&root).map_err(|_| "sync install root")?;
    Ok(Some(copied))
}

/// The fork's state directory, if present and the device uid's or root's and
/// not writable by others. Anything else is not migrated.
fn open_fork(fork: &Path, owner: (u32, u32)) -> Result<Option<OwnedFd>> {
    let fd = match rustix::fs::open(fork, DIRECTORY, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => return Ok(None),
        Err(_) => return Err("open fork state"),
    };
    let meta = fstat(&fd).map_err(|_| "inspect fork state")?;
    let trusted = (meta.st_uid == owner.0 || meta.st_uid == 0) && meta.st_mode & 0o022 == 0;
    Ok(trusted.then_some(fd))
}

fn is_empty(dir: &OwnedFd) -> Result<bool> {
    for entry in Dir::read_from(dir).map_err(|_| "list device state")? {
        let entry = entry.map_err(|_| "list device state")?;
        if ![c".", c".."].contains(&entry.file_name()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A new directory the device uid owns, with `mode`.
fn directory<P: Arg + Copy>(parent: &OwnedFd, name: P, owner: (u32, u32), mode: RawMode) -> Result<OwnedFd> {
    mkdirat(parent, name, Mode::from_raw_mode(0o700)).map_err(|_| "create device state directory")?;
    let fd = openat(parent, name, DIRECTORY, Mode::empty()).map_err(|_| "open device state directory")?;
    fchown(&fd, Some(Uid::from_raw(owner.0)), Some(Gid::from_raw(owner.1))).map_err(|_| "own device state")?;
    fchmod(&fd, Mode::from_raw_mode(mode)).map_err(|_| "protect device state")?;
    Ok(fd)
}

fn copy_tree(source: &OwnedFd, target: &OwnedFd, owner: (u32, u32), depth: usize, copied: &mut Copied) -> Result<()> {
    for entry in Dir::read_from(source).map_err(|_| "list fork state")? {
        let entry = entry.map_err(|_| "list fork state")?;
        let name = entry.file_name();
        if [c".", c".."].contains(&name) {
            continue;
        }
        let Some(name) = name.to_str().ok().filter(|name| !name.starts_with('.')) else {
            copied.skipped += 1;
            continue;
        };
        let stat = statat(source, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| "inspect fork state")?;
        let carried = match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory if depth > 1 => copy_directory(source, target, name, owner, depth, copied)?,
            FileType::RegularFile => copy_file(source, target, name, owner, copied)?,
            _ => false,
        };
        if !carried {
            copied.skipped += 1;
        }
    }
    Ok(())
}

fn copy_directory(
    source: &OwnedFd,
    target: &OwnedFd,
    name: &str,
    owner: (u32, u32),
    depth: usize,
    copied: &mut Copied,
) -> Result<bool> {
    let from = match openat(source, name, DIRECTORY, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP | Errno::NOTDIR | Errno::NOENT) => return Ok(false),
        Err(_) => return Err("open fork state directory"),
    };
    let meta = fstat(&from).map_err(|_| "inspect fork state directory")?;
    if meta.st_uid != owner.0 {
        return Ok(false);
    }
    let to = directory(target, name, owner, meta.st_mode & 0o777)?;
    copy_tree(&from, &to, owner, depth - 1, copied)?;
    rustix::fs::fsync(&to).map_err(|_| "sync device state directory")?;
    Ok(true)
}

fn copy_file(source: &OwnedFd, target: &OwnedFd, name: &str, owner: (u32, u32), copied: &mut Copied) -> Result<bool> {
    let read = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = match openat(source, name, read, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP | Errno::NOENT) => return Ok(false),
        Err(_) => return Err("open fork state file"),
    };
    let stat = fstat(&fd).map_err(|_| "inspect fork state file")?;
    let size = u64::try_from(stat.st_size).map_err(|_| "inspect fork state file")?;
    let regular = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile && stat.st_nlink == 1;
    if !regular
        || stat.st_uid != owner.0
        || size > FILE_BYTES
        || copied.files >= TOTAL_FILES
        || copied.bytes + size > TOTAL_BYTES
    {
        return Ok(false);
    }
    let create = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let out = openat(target, name, create, Mode::from_raw_mode(0o600)).map_err(|_| "create device state file")?;
    fchown(&out, Some(Uid::from_raw(owner.0)), Some(Gid::from_raw(owner.1))).map_err(|_| "own device state file")?;
    fchmod(&out, Mode::from_raw_mode(stat.st_mode & 0o777)).map_err(|_| "protect device state file")?;
    let mut out = File::from(out);
    let written = std::io::copy(&mut File::from(fd).take(size + 1), &mut out).map_err(|_| "copy fork state file")?;
    if written != size {
        return Err("fork state file changed during copy");
    }
    out.sync_all().map_err(|_| "sync device state file")?;
    copied.files += 1;
    copied.bytes += size;
    Ok(true)
}

/// Remove an interrupted copy. Nothing is followed: a link is unlinked itself.
fn remove(parent: &impl AsFd, name: &CStr, depth: usize) -> Result<()> {
    let stat = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err("inspect interrupted device state copy"),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return unlinkat(parent, name, AtFlags::empty()).map_err(|_| "remove interrupted device state copy");
    }
    if depth == 0 {
        return Err("interrupted device state copy too deep");
    }
    let fd = openat(parent, name, DIRECTORY, Mode::empty()).map_err(|_| "open interrupted device state copy")?;
    let names: Vec<CString> = Dir::read_from(&fd)
        .map_err(|_| "list interrupted device state copy")?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.file_name().to_owned())
        .filter(|entry: &CString| ![c".", c".."].contains(&entry.as_c_str()))
        .collect();
    for child in &names {
        remove(&fd, child, depth - 1)?;
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|_| "remove interrupted device state copy")
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
