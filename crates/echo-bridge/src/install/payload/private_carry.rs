//! Read the same installer path table used by the streamed device adapter.
use rustix::fs::{AtFlags, FileType, Stat, statat};
use std::{fs::File, os::unix::ffi::OsStrExt as _, path::Path};

use super::{Result, files};

const ADAPTER: &str = include_str!("../../../../../scripts/echo-install-setup.sh");
pub(in crate::install) const PRIMARY_HOME: &str = "codex-home";
pub(in crate::install) const API_HOME: &str = "codex-home-api-key";
pub(in crate::install) const API_TMP_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_API_KEY_TMP_V3";

pub(super) fn retain_capability() {
    // The host detects these bytes in the verified candidate, even after stripping.
    std::hint::black_box(b"PORTOS_ECHO_A2_PRIVATE_CARRY_FILTER_V1");
    std::hint::black_box(b"PORTOS_ECHO_A2_PRIVATE_CARRY_TMP_V2");
    std::hint::black_box(API_TMP_CAPABILITY);
}

#[derive(PartialEq, Eq)]
pub(in crate::install) enum ApiHome {
    Absent,
    Managed,
    Retained,
}

pub(in crate::install) fn api_home(private: &File) -> Result<ApiHome> {
    let Some(meta) = entry(private, API_HOME)? else {
        return Ok(ApiHome::Absent);
    };
    if FileType::from_raw_mode(meta.st_mode) == FileType::Directory
        && managed_api_home(&files::source_dir(private, Path::new(API_HOME))?)?
    {
        Ok(ApiHome::Managed)
    } else {
        Ok(ApiHome::Retained)
    }
}

// Match the Codex API-key reservation layout without relying on the current
// live mode or auth.json, which is removed when the fork switches to ChatGPT.
pub(in crate::install) fn managed_api_home(home: &File) -> Result<bool> {
    let meta = home.metadata().map_err(|_| "inspect Codex API-key home")?;
    Ok(files::mode(&meta) & 0o777 == 0o700
        && entry(home, ".echo-codex-api-key-owner")?
            .is_some_and(|meta| FileType::from_raw_mode(meta.st_mode) == FileType::RegularFile && meta.st_nlink == 1)
        && entry(home, "work")?.is_some_and(|meta| FileType::from_raw_mode(meta.st_mode) == FileType::Directory)
        && entry(home, ".echo-codex-owner")?.is_none()
        && entry(home, ".git")?.is_none())
}

fn entry(dir: &File, name: &str) -> Result<Option<Stat>> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) => Ok(Some(meta)),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err("inspect Codex API-key home"),
    }
}

pub(in crate::install) fn startup_tmp(child: &Path, kind: FileType) -> bool {
    child == Path::new("tmp") && kind == FileType::Directory
}

pub(super) fn disposable(path: &Path, kind: FileType) -> bool {
    class(path).is_some_and(|(expected, _)| expected == kind)
}

pub(in crate::install) fn class(path: &Path) -> Option<(FileType, usize)> {
    let (_, table) = ADAPTER.split_once("<<'PRIVATE_CARRY_POLICY'\n")?;
    table
        .lines()
        .take_while(|line| *line != "PRIVATE_CARRY_POLICY")
        .find_map(|line| {
            let (kind, entry) = line.split_once(' ')?;
            let (class, pattern) = entry.split_once(' ')?;
            if !matches_leaf(path, Path::new(pattern)) {
                return None;
            }
            let class = ["tmp", "cache", "sqlite", "logs", "trace"]
                .iter()
                .position(|label| *label == class)?;
            let kind = match kind {
                "d" => FileType::Directory,
                "f" => FileType::RegularFile,
                _ => return None,
            };
            Some((kind, class))
        })
}

fn matches_leaf(path: &Path, pattern: &Path) -> bool {
    if path.parent() != pattern.parent() {
        return false;
    }
    let (Some(leaf), Some(pattern)) = (path.file_name(), pattern.file_name().and_then(std::ffi::OsStr::to_str)) else {
        return false;
    };
    let leaf = leaf.as_bytes();
    match pattern.split_once('*') {
        Some((prefix, suffix)) => leaf
            .strip_prefix(prefix.as_bytes())
            .is_some_and(|rest| rest.ends_with(suffix.as_bytes())),
        None => leaf == pattern.as_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_carry_policy_matches_each_class_and_kind() {
        for (path, kind) in [
            ("codex-home/.tmp", FileType::Directory),
            ("codex-home/tmp", FileType::Directory),
            ("codex-home/cache", FileType::Directory),
            ("codex-home/logs_2.sqlite", FileType::RegularFile),
            ("codex-home/logs_2.sqlite-wal", FileType::RegularFile),
            ("codex-home/logs_2.sqlite-shm", FileType::RegularFile),
            ("bridge.log.1", FileType::RegularFile),
            ("bridge.log.2", FileType::RegularFile),
            ("bridge.trace.1", FileType::RegularFile),
            ("bridge.trace.2", FileType::RegularFile),
        ] {
            let path = Path::new(path);
            assert!(disposable(path, kind), "{path:?}");
            assert!(!disposable(path, FileType::Symlink), "{path:?}");
            let other = if kind == FileType::Directory {
                FileType::RegularFile
            } else {
                FileType::Directory
            };
            assert!(!disposable(path, other), "{path:?}");
        }
    }

    #[test]
    fn private_carry_policy_preserves_lookalikes() {
        for name in [
            "credentials/logs_2.sqlite",
            "codex-home/credentials/logs_2.sqlite",
            "codex-home/logs_2.sqlite.backup",
            "codex-home/credentials/cache",
            "codex-home/credentials/tmp",
            "snapshots/codex-home/tmp",
            "snapshots/codex-home/cache",
            "audit/bridge.log.1",
            "bridge.log",
            "bridge.trace",
            "bridge.log.3",
        ] {
            for kind in [FileType::RegularFile, FileType::Directory] {
                assert!(!disposable(Path::new(name), kind), "{name}");
            }
        }
    }

    #[test]
    fn private_carry_policy_prunes_only_the_immediate_tmp_directory() {
        assert!(startup_tmp(Path::new("tmp"), FileType::Directory));
        for (path, kind) in [
            ("tmp", FileType::Symlink),
            ("tmp", FileType::RegularFile),
            (".tmp", FileType::Directory),
            ("credentials/tmp", FileType::Directory),
            ("codex-home-api-key/tmp", FileType::Directory),
        ] {
            assert!(!startup_tmp(Path::new(path), kind), "{path}");
        }
    }
}
