use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File, Metadata},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use echo_boot::{Result, layout};
use rustix::fs::{self as unix, CWD, Mode, OFlags};
use sha2::{Digest as _, Sha256};

const OPEN: OFlags = OFlags::NOFOLLOW.union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);

pub(super) const ROOT: Owner = Owner(0, 0);
pub(super) const CORE: Owner = Owner(9999, 9999);
pub(super) const DEVICE: Owner = Owner(1000, 1000);

#[derive(Clone, Copy)]
pub(super) struct Owner(pub u32, pub u32);

pub(super) struct Files<'a> {
    pub root: &'a Path,
    pub root_uid: u32,
    pub set_owner: fn(&File, Owner) -> Result<()>,
}

impl Files<'_> {
    pub(super) fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative.trim_start_matches('/'))
    }

    pub(super) fn protected(&self, path: &Path) -> Result<File> {
        let relative = path.strip_prefix(self.root).map_err(|_| "path outside device root")?;
        let mut dir = open_dir(self.root)?;
        self.check_root_dir(&dir)?;
        for (index, segment) in relative.components().enumerate() {
            let std::path::Component::Normal(segment) = segment else {
                return Err("untrusted directory");
            };
            dir = unix::openat(&dir, segment, OPEN | OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())
                .map(File::from)
                .map_err(|_| "untrusted directory")?;
            if index == 0 && segment == "data" && android_data(&dir)? {
                continue;
            }
            self.check_root_dir(&dir)?;
        }
        Ok(dir)
    }

    fn check_root_dir(&self, file: &File) -> Result<()> {
        let meta = file.metadata().map_err(|_| "inspect directory")?;
        if meta.uid() == self.root_uid && meta.mode() & 0o022 == 0 {
            Ok(())
        } else {
            Err("untrusted directory")
        }
    }

    pub(super) fn trusted_file(&self, path: &Path) -> Result<File> {
        let parent = self.protected(path.parent().ok_or("file parent missing")?)?;
        let name = path.file_name().ok_or("file name missing")?;
        let file = if path.parent() == Some(self.path(layout::ROOT).join(layout::BIN).as_path()) {
            read_release_at(&parent, name)?
        } else {
            read_at(&parent, Path::new(name))?
        };
        let meta = file.metadata().map_err(|_| "inspect trusted file")?;
        if meta.uid() != self.root_uid || meta.mode() & 0o7022 != 0 {
            return Err("untrusted file");
        }
        Ok(file)
    }

    pub(super) fn directory(&self, path: &Path, owner: Owner, mode: u32) -> Result<()> {
        DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|_| "create install directory")?;
        self.metadata(&open_dir(path)?, owner, mode)?;
        sync_parent(path)
    }

    pub(super) fn copy(&self, mut source: File, path: &Path, owner: Owner, mode: u32) -> Result<()> {
        let mut target = create(path)?;
        io::copy(&mut source, &mut target).map_err(|_| "copy install file")?;
        self.publish_file(&target, path, owner, mode)
    }

    pub(super) fn stage(&self, source: &mut impl Read, size: u64, path: &Path, mode: u32) -> Result<()> {
        let mut target = create(path)?;
        if io::copy(&mut source.take(size), &mut target).map_err(|_| "read staged release input")? != size {
            return Err("truncated staged release input");
        }
        self.publish_file(&target, path, ROOT, mode)
    }

    /// Moves `source` to `path` without copying its bytes when both share a
    /// filesystem, then sets its owner and mode and syncs it. Returns whether
    /// it moved: across filesystems it copies and `source` stays in place.
    /// `source` must be a trusted single-link file; a failure after the move
    /// puts it back, so an error never leaves it at `path`.
    pub(super) fn move_in(&self, source: &Path, path: &Path, owner: Owner, mode: u32) -> Result<bool> {
        let staged = self.trusted_file(source)?;
        let before = staged.metadata().map_err(|_| "inspect install file")?;
        match fs::rename(source, path) {
            Ok(()) => {
                let moved = sync_parent(source).and_then(|()| {
                    let file = unix::open(path, OPEN | OFlags::RDONLY, Mode::empty())
                        .map(File::from)
                        .map_err(|_| "open moved install file")?;
                    let meta = file.metadata().map_err(|_| "inspect moved install file")?;
                    if !meta.is_file() || meta.nlink() != 1 || (meta.dev(), meta.ino()) != (before.dev(), before.ino())
                    {
                        return Err("install file changed while moving");
                    }
                    self.publish_file(&file, path, owner, mode)
                });
                if let Err(error) = moved {
                    rename(path, source)?;
                    return Err(error);
                }
                Ok(true)
            }
            Err(error) if error.raw_os_error() == Some(rustix::io::Errno::XDEV.raw_os_error()) => {
                self.copy(staged, path, owner, mode)?;
                Ok(false)
            }
            Err(_) => Err("move install file"),
        }
    }

    /// The installer's one atomic replace of a `CORE` 0600 file in a directory
    /// it holds open: writes `temp` under the protected install work
    /// directory, renames it to `leaf` in `target`, then syncs `target`. The
    /// temp is removed whether or not the rename happened. `failed` names the
    /// rename and the sync error.
    pub(super) fn replace_private(
        &self,
        temp: &str,
        target: &File,
        leaf: &str,
        bytes: &[u8],
        failed: (&'static str, &'static str),
    ) -> Result<()> {
        let work = self.path("/data/local/echo/bin/.install");
        let root = self.protected(&work)?;
        let temporary = work.join(temp);
        remove(&temporary)?;
        let result = self.write(&temporary, bytes, CORE, 0o600).and_then(|()| {
            unix::renameat(&root, temp, target, leaf).map_err(|_| failed.0)?;
            target.sync_all().map_err(|_| failed.1)
        });
        remove(&temporary).and(result)
    }

    pub(super) fn write(&self, path: &Path, bytes: &[u8], owner: Owner, mode: u32) -> Result<()> {
        let mut target = create(path)?;
        target.write_all(bytes).map_err(|_| "write install file")?;
        self.publish_file(&target, path, owner, mode)
    }

    fn publish_file(&self, file: &File, path: &Path, owner: Owner, mode: u32) -> Result<()> {
        self.metadata(file, owner, mode)?;
        file.sync_all().map_err(|_| "sync install file")?;
        sync_parent(path)
    }

    fn metadata(&self, file: &File, owner: Owner, mode: u32) -> Result<()> {
        (self.set_owner)(file, owner)?;
        unix::fchmod(file, Mode::from_bits_truncate(mode)).map_err(|_| "set install permissions")
    }
}

fn android_data(file: &File) -> Result<bool> {
    if !cfg!(target_os = "android") {
        return Ok(false);
    }
    // Android init owns this mount through system:system. Every descendant
    // of it still passes the installer policy for a root-owned directory.
    let meta = file.metadata().map_err(|_| "inspect Android data mount")?;
    if (meta.uid(), meta.gid(), mode(&meta)) != (1000, 1000, 0o771) {
        return Ok(false);
    }
    let mounts = fs::read_to_string("/proc/self/mountinfo").map_err(|_| "inspect Android mounts")?;
    Ok(mounts
        .lines()
        .any(|line| line.split_ascii_whitespace().nth(4) == Some("/data")))
}

pub(super) fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err("inspect install path"),
    }
}

pub(super) fn open_dir(path: &Path) -> Result<File> {
    unix::open(path, OPEN | OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())
        .map(File::from)
        .map_err(|_| "open install directory")
}

pub(super) fn read_at(dir: impl std::os::fd::AsFd, path: &Path) -> Result<File> {
    let file = unix::openat(dir, path, OPEN | OFlags::RDONLY, Mode::empty())
        .map(File::from)
        .map_err(|_| "open install file")?;
    let meta = file.metadata().map_err(|_| "inspect install file")?;
    if meta.is_file() && meta.nlink() == 1 {
        Ok(file)
    } else {
        Err("unsafe install file")
    }
}

/// As `read_at`, except that a release slot and `bin/boot` may be two links to
/// one file in the release directory (`layout::RELEASE_LINKS`).
fn read_release_at(dir: &File, name: &OsStr) -> Result<File> {
    let file = unix::openat(dir, name, OPEN | OFlags::RDONLY, Mode::empty())
        .map(File::from)
        .map_err(|_| "open install file")?;
    let meta = file.metadata().map_err(|_| "inspect install file")?;
    let own = unix::fstat(&file).map_err(|_| "inspect install file")?;
    let allowed = name.to_str().is_some_and(|name| {
        layout::release_links_allowed(name, meta.nlink(), |other| {
            unix::statat(dir, other, unix::AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|link| {
                unix::FileType::from_raw_mode(link.st_mode) == unix::FileType::RegularFile
                    && link.st_dev == own.st_dev
                    && link.st_ino == own.st_ino
            })
        })
    });
    if meta.is_file() && allowed {
        Ok(file)
    } else {
        Err("unsafe install file")
    }
}

/// Makes `bin/boot` a second link to the release slot `slot` (see
/// `layout::RELEASE_LINKS`). Linking happens under a transient name that the
/// supervisor clears at start, then a rename publishes it.
pub(super) fn link_boot(bin: &Path, slot: &str) -> Result<()> {
    let boot = bin.join(layout::BOOT);
    let wanted = fs::symlink_metadata(bin.join(slot)).map_err(|_| "inspect boot release")?;
    if fs::symlink_metadata(&boot).is_ok_and(|meta| meta.dev() == wanted.dev() && meta.ino() == wanted.ino()) {
        // Renaming a link over another link to the same file changes nothing.
        return Ok(());
    }
    let temp = bin.join(layout::BOOT_LINK);
    remove(&temp)?;
    fs::hard_link(bin.join(slot), &temp).map_err(|_| "link boot release")?;
    rename(&temp, &boot)
}

pub(super) fn read_text(file: File, limit: u64) -> Result<String> {
    let mut text = String::new();
    file.take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|_| "read install data")?;
    if text.len() as u64 > limit {
        return Err("install data exceeds limit");
    }
    Ok(text)
}

/// Reads `path` to its end, or until `deadline` on the `now` clock, so its
/// pages are in the page cache. A missing file or a read error stops early:
/// the read is only a hint. Returns the bytes read.
pub(in crate::install) fn warm(path: &Path, deadline: Duration, now: impl Fn() -> Duration) -> u64 {
    let Ok(mut file) = File::open(path) else {
        return 0;
    };
    let mut buffer = vec![0; 1 << 20];
    let mut read = 0;
    while now() < deadline {
        match file.read(&mut buffer).map(u64::try_from) {
            Ok(Ok(count @ 1..)) => read += count,
            _ => break,
        }
    }
    read
}

pub(super) fn digest(mut file: File) -> Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = [0; 8192];
    loop {
        let count = file.read(&mut buffer).map_err(|_| "hash install file")?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    hex_digest(&digest.finalize())
}

pub(super) fn hex_digest(digest: &[u8]) -> Result<String> {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in digest {
        write!(hex, "{byte:02x}").map_err(|_| "encode install digest")?;
    }
    Ok(hex)
}

pub(super) fn source_dir(parent: &File, name: &Path) -> Result<File> {
    unix::openat(parent, name, OPEN | OFlags::RDONLY | OFlags::DIRECTORY, Mode::empty())
        .map(File::from)
        .map_err(|_| "unsafe source directory")
}

pub(super) fn copy_tree(
    files: &Files<'_>,
    source: &File,
    destination: &Path,
    owner: Owner,
    mode: u32,
    depth: u8,
) -> Result<()> {
    copy_tree_filtered(files, source, destination, owner, mode, depth, |_, _| false)
}

/// The exclusion predicate applies only to immediate children of this source.
pub(super) fn copy_tree_filtered(
    files: &Files<'_>,
    source: &File,
    destination: &Path,
    owner: Owner,
    mode: u32,
    depth: u8,
    exclude: impl Fn(&Path, unix::FileType) -> bool,
) -> Result<()> {
    if depth == 0 {
        return Err("source tree too deep");
    }
    files.directory(destination, owner, mode)?;
    let entries = unix::Dir::read_from(source).map_err(|_| "read source directory")?;
    for entry in entries {
        let entry = entry.map_err(|_| "read source entry")?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        let name = Path::new(OsStr::from_bytes(name));
        let target = destination.join(name);
        let meta = unix::statat(source, name, unix::AtFlags::SYMLINK_NOFOLLOW).map_err(|_| "inspect source entry")?;
        let kind = unix::FileType::from_raw_mode(meta.st_mode);
        if exclude(name, kind) {
            continue;
        }
        if kind == unix::FileType::Directory {
            copy_tree(files, &source_dir(source, name)?, &target, owner, mode, depth - 1)?;
        } else {
            files.copy(read_at(source, name)?, &target, owner, mode & 0o666)?;
        }
    }
    Ok(())
}

pub(super) fn rename(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).map_err(|_| "rename install path")?;
    sync_parent(from)?;
    sync_parent(to)
}

/// Atomically swaps two names on one filesystem (`renameat2` with
/// `RENAME_EXCHANGE`). Each name refers to a whole file before and after.
pub(super) fn exchange(first: &Path, second: &Path) -> Result<()> {
    unix::renameat_with(CWD, first, CWD, second, unix::RenameFlags::EXCHANGE).map_err(|_| "exchange install paths")?;
    sync_parent(first)?;
    sync_parent(second)
}

pub(super) fn remove(path: &Path) -> Result<()> {
    if exists(path)? {
        let meta = fs::symlink_metadata(path).map_err(|_| "inspect removal path")?;
        let result = if meta.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        result.map_err(|_| "remove install path")?;
        sync_parent(path)?;
    }
    Ok(())
}

pub(super) fn remove_empty_directory(path: &Path) -> Result<()> {
    match fs::remove_dir(path) {
        Ok(()) => sync_parent(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("restore fresh install directory"),
    }
}

pub(super) fn mode(meta: &Metadata) -> u32 {
    meta.mode() & 0o7777
}

fn create(path: &Path) -> Result<File> {
    unix::openat(
        CWD,
        path,
        OPEN | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
        Mode::RUSR | Mode::WUSR,
    )
    .map(File::from)
    .map_err(|_| "create install file")
}

fn sync_parent(path: &Path) -> Result<()> {
    open_dir(path.parent().ok_or("install path parent missing")?)?
        .sync_all()
        .map_err(|_| "sync install directory")
}
