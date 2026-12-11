//! The notes tools' tree, copied once into the exec workspace (B2).
//!
//! Codex's file tools see only `home/workspace`, so the launcher, still root,
//! copies `home/notes` to `workspace/notes` the first time the target is
//! absent; since the notes tools retired (B6), `install --update` copies too.
//! The original stays in place. Only directories and singly linked regular files the core owns are
//! copied, within the notes tools' own bounds; links and anything else are
//! skipped. The copy is staged under a reserved name and renamed into place,
//! so an interrupted copy starts over at the next launch.
use super::launch::Owners;
use rustix::{
    fd::{AsFd, OwnedFd},
    fs::{AtFlags, Dir, FileType, Mode, OFlags, fchmod, fchown, fstat, mkdirat, openat, renameat, statat, unlinkat},
    io::Errno,
    path::Arg,
    process::{Gid, Uid},
};
use std::{
    ffi::{CStr, CString},
    fs::File,
    io::{Read as _, Write as _},
};

type Result<T> = std::result::Result<T, &'static str>;

const NOTES: &str = "notes";
const STAGING: &CStr = c".notes-migration";
/// The notes tools allow three directory levels, then the file.
const DEPTH: usize = 4;
const FILE_BYTES: u64 = 65_536;
const TOTAL_BYTES: u64 = 16 << 20;
const TOTAL_FILES: usize = 1024;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// What one copy carried over.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Copied {
    pub(super) files: usize,
    pub(super) bytes: u64,
    pub(super) skipped: usize,
}

/// Copy `home/notes` into `workspace/notes` unless the target exists or there
/// are no notes. Returns what was copied, or `None` when nothing was to do.
pub(super) fn migrate(home: &OwnedFd, workspace: &OwnedFd, owners: Owners) -> Result<Option<Copied>> {
    match statat(workspace, NOTES, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => return Ok(None),
        Err(Errno::NOENT) => (),
        Err(_) => return Err("inspect workspace notes"),
    }
    let source = match openat(home, NOTES, DIRECTORY, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => return Ok(None),
        Err(_) => return Err("open home notes"),
    };
    if fstat(&source).map_err(|_| "inspect home notes")?.st_uid != owners.core.0 {
        return Ok(None);
    }
    remove(workspace, STAGING, DEPTH)?;
    let staged = directory(workspace, STAGING, owners.exec)?;
    let mut copied = Copied::default();
    copy_tree(&source, &staged, owners, DEPTH, &mut copied)?;
    rustix::fs::fsync(&staged).map_err(|_| "sync notes copy")?;
    renameat(workspace, STAGING, workspace, NOTES).map_err(|_| "publish notes copy")?;
    rustix::fs::fsync(workspace).map_err(|_| "sync workspace")?;
    Ok(Some(copied))
}

/// A new directory the exec uid owns, closed to others.
fn directory<P: Arg + Copy>(parent: &OwnedFd, name: P, exec: (u32, u32)) -> Result<OwnedFd> {
    mkdirat(parent, name, Mode::from_raw_mode(0o700)).map_err(|_| "create notes directory")?;
    let fd = openat(parent, name, DIRECTORY, Mode::empty()).map_err(|_| "open notes directory")?;
    fchown(&fd, Some(Uid::from_raw(exec.0)), Some(Gid::from_raw(exec.1))).map_err(|_| "own notes directory")?;
    fchmod(&fd, Mode::from_raw_mode(0o700)).map_err(|_| "protect notes directory")?;
    Ok(fd)
}

fn copy_tree(source: &OwnedFd, target: &OwnedFd, owners: Owners, depth: usize, copied: &mut Copied) -> Result<()> {
    for entry in Dir::read_from(source).map_err(|_| "list notes")? {
        let entry = entry.map_err(|_| "list notes")?;
        let name = entry.file_name();
        if [c".", c".."].contains(&name) {
            continue;
        }
        let Some(name) = name.to_str().ok().filter(|name| !name.starts_with('.')) else {
            copied.skipped += 1;
            continue;
        };
        let stat = statat(source, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| "inspect note")?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        let carried = match kind {
            FileType::Directory if depth > 1 => copy_directory(source, target, name, owners, depth, copied)?,
            FileType::RegularFile => copy_file(source, target, name, owners, copied)?,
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
    owners: Owners,
    depth: usize,
    copied: &mut Copied,
) -> Result<bool> {
    let from = match openat(source, name, DIRECTORY, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP | Errno::NOTDIR | Errno::NOENT) => return Ok(false),
        Err(_) => return Err("open notes directory"),
    };
    if fstat(&from).map_err(|_| "inspect notes directory")?.st_uid != owners.core.0 {
        return Ok(false);
    }
    let to = directory(target, name, owners.exec)?;
    copy_tree(&from, &to, owners, depth - 1, copied)?;
    rustix::fs::fsync(&to).map_err(|_| "sync notes directory")?;
    Ok(true)
}

fn copy_file(source: &OwnedFd, target: &OwnedFd, name: &str, owners: Owners, copied: &mut Copied) -> Result<bool> {
    let read = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = match openat(source, name, read, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP | Errno::NOENT) => return Ok(false),
        Err(_) => return Err("open note"),
    };
    let stat = fstat(&fd).map_err(|_| "inspect note")?;
    let size = u64::try_from(stat.st_size).map_err(|_| "inspect note")?;
    let regular = FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile && stat.st_nlink == 1;
    if !regular
        || stat.st_uid != owners.core.0
        || size > FILE_BYTES
        || copied.files >= TOTAL_FILES
        || copied.bytes + size > TOTAL_BYTES
    {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    File::from(fd)
        .take(FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "read note")?;
    if bytes.len() as u64 != size {
        return Ok(false);
    }
    let create = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let out = openat(target, name, create, Mode::from_raw_mode(0o600)).map_err(|_| "create note copy")?;
    let (uid, gid) = owners.exec;
    fchown(&out, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid))).map_err(|_| "own note copy")?;
    fchmod(&out, Mode::from_raw_mode(0o600)).map_err(|_| "protect note copy")?;
    let mut out = File::from(out);
    out.write_all(&bytes)
        .and_then(|()| out.sync_all())
        .map_err(|_| "write note copy")?;
    copied.files += 1;
    copied.bytes += size;
    Ok(true)
}

/// Remove an interrupted copy. Nothing is followed: a link is unlinked itself.
fn remove(parent: &impl AsFd, name: &CStr, depth: usize) -> Result<()> {
    let stat = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(()),
        Err(_) => return Err("inspect interrupted notes copy"),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::Directory {
        return unlinkat(parent, name, AtFlags::empty()).map_err(|_| "remove interrupted notes copy");
    }
    if depth == 0 {
        return Err("interrupted notes copy too deep");
    }
    let fd = openat(parent, name, DIRECTORY, Mode::empty()).map_err(|_| "open interrupted notes copy")?;
    let names: Vec<CString> = Dir::read_from(&fd)
        .map_err(|_| "list interrupted notes copy")?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.file_name().to_owned())
        .filter(|entry: &CString| ![c".", c".."].contains(&entry.as_c_str()))
        .collect();
    for child in &names {
        remove(&fd, child, depth - 1)?;
    }
    unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|_| "remove interrupted notes copy")
}
