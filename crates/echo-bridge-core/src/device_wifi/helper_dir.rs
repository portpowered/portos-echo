//! Private per-spawn directories that hold the Wi-Fi helper dex.
//!
//! ART writes `oat/<isa>/` next to the dex it loads, so each directory is
//! removed as a whole, and leftovers from earlier bridge processes are swept.
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const PREFIX: &str = ".wifi-";
static NEXT: AtomicU64 = AtomicU64::new(0);

/// `<parent>/.wifi-<pid>-<id>/helper.dex`, removed with its directory on drop.
pub(super) struct HelperDir(PathBuf);

impl HelperDir {
    pub(super) fn create(parent: &Path, dex: &[u8]) -> io::Result<Self> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("{PREFIX}{}-{id}", std::process::id()));
        let builder = {
            let mut builder = DirBuilder::new();
            builder.mode(0o700);
            builder
        };
        match builder.create(&path) {
            // Ids are unique within this process, so an existing entry is a
            // leftover of an earlier process that had the same pid.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                remove(&path);
                builder.create(&path)?;
            }
            other => other?,
        }
        let helper = Self(path);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(helper.dex())?
            .write_all(dex)?;
        Ok(helper)
    }

    pub(super) fn dex(&self) -> PathBuf {
        self.0.join("helper.dex")
    }
}

impl Drop for HelperDir {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Remove `.wifi-<pid>-<n>` directories in `parent` left by other processes.
/// Symlinks, files and any other name are kept. Returns how many were removed.
pub(super) fn sweep(parent: &Path, pid: u32) -> usize {
    let Ok(entries) = fs::read_dir(parent) else {
        return 0;
    };
    let pid = pid.to_string();
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let stale = name.to_str().and_then(owner).is_some_and(|owner| owner != pid);
        // `file_type` does not follow symlinks.
        if stale && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove(&entry.path());
            removed += 1;
        }
    }
    removed
}

/// The pid part of an exact `.wifi-<digits>-<digits>` name.
fn owner(name: &str) -> Option<&str> {
    let (pid, id) = name.strip_prefix(PREFIX)?.split_once('-')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    (digits(pid) && digits(id)).then_some(pid)
}

/// `remove_dir_all` removes symlinks inside the tree instead of following them.
fn remove(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn drop_removes_the_helper_dir_with_its_oat_tree_without_following_links() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"x").unwrap();
        let helper = HelperDir::create(root.path(), b"dex").unwrap();
        let dir = helper.dex().parent().unwrap().to_owned();
        assert_eq!(fs::read(helper.dex()).unwrap(), b"dex");
        fs::create_dir_all(dir.join("oat/arm")).unwrap();
        fs::write(dir.join("oat/arm/helper.odex"), b"odex").unwrap();
        symlink(&outside, dir.join("oat/arm/escape")).unwrap();
        drop(helper);
        assert!(!dir.exists());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"x");
    }

    #[test]
    fn create_replaces_a_leftover_from_an_earlier_process_with_the_same_pid() {
        let root = tempfile::tempdir().unwrap();
        let next = NEXT.load(Ordering::Relaxed);
        let names: Vec<_> = (next..next + 16)
            .map(|id| root.path().join(format!("{PREFIX}{}-{id}", std::process::id())))
            .collect();
        for name in &names {
            fs::create_dir_all(name.join("oat/arm")).unwrap();
        }
        let helper = HelperDir::create(root.path(), b"dex").unwrap();
        assert_eq!(fs::read(helper.dex()).unwrap(), b"dex");
        assert!(!helper.dex().parent().unwrap().join("oat").exists());
    }

    #[test]
    fn sweep_removes_only_foreign_wifi_dirs() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let pid = std::process::id();
        let outside = tempfile::tempdir().unwrap();
        for stale in [".wifi-1-2", ".wifi-77-0"] {
            fs::create_dir_all(dir.join(stale).join("oat/arm")).unwrap();
            fs::write(dir.join(stale).join("helper.dex"), b"dex").unwrap();
        }
        let ours = format!(".wifi-{pid}-3");
        let kept_dirs = [
            ours.as_str(),
            ".wifi-1-2x",
            ".wifi-a-1",
            ".wifi-1-",
            ".wifi--1",
            "wifi-1-2",
            ".wifi-1",
        ];
        for name in kept_dirs {
            fs::create_dir_all(dir.join(name).join("oat/arm")).unwrap();
        }
        fs::write(dir.join(".wifi-3-4"), b"file").unwrap();
        fs::write(dir.join("wifi.sock"), b"").unwrap();
        symlink(outside.path(), dir.join(".wifi-5-6")).unwrap();

        assert_eq!(sweep(dir, pid), 2);

        assert!(!dir.join(".wifi-1-2").exists());
        assert!(!dir.join(".wifi-77-0").exists());
        for name in kept_dirs {
            assert!(dir.join(name).join("oat/arm").is_dir(), "{name} was removed");
        }
        assert!(dir.join(".wifi-3-4").is_file());
        assert!(dir.join("wifi.sock").is_file());
        assert!(fs::symlink_metadata(dir.join(".wifi-5-6")).unwrap().is_symlink());
        assert!(outside.path().is_dir());
    }
}
