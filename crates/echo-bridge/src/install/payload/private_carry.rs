//! Read the same installer path table used by the streamed device adapter.
use rustix::fs::{self as unix, AtFlags, FileType, Mode, OFlags, Stat};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    os::unix::ffi::OsStrExt as _,
    path::Path,
    process::{Command, Stdio},
};

use super::{Files, LEGACY, Result, files, layout};

const ADAPTER: &str = include_str!("../../../../../scripts/echo-install-setup.sh");
const LAB_ADAPTER: &str = include_str!("../../../../../scripts/echo-install-lab-residue.sh");
const OWNER: &str = "bridge.toml.lab-owner";
const UNKNOWN: &str = "unverified legacy lab residue";
pub(in crate::install) const PRIMARY_HOME: &str = "codex-home";
pub(in crate::install) const API_HOME: &str = "codex-home-api-key";
pub(in crate::install) const API_TMP_CAPABILITY: &[u8] = b"PORTOS_ECHO_A2_PRIVATE_CARRY_API_KEY_TMP_V3";
type Identity = (u64, u64);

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
    let managed = FileType::from_raw_mode(meta.st_mode) == FileType::Directory
        && managed_api_home(&files::source_dir(private, Path::new(API_HOME))?)?;
    Ok(if managed { ApiHome::Managed } else { ApiHome::Retained })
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
    match unix::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) => Ok(Some(meta)),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err("inspect Codex API-key home"),
    }
}

pub(in crate::install) fn startup_tmp(child: &Path, kind: FileType) -> bool {
    child == Path::new("tmp") && kind == FileType::Directory
}

#[derive(Clone, Copy)]
struct Pair {
    member: &'static str,
    name: &'static str,
    kind: FileType,
}

#[derive(Clone, Copy)]
struct PairMetadata {
    id: Identity,
    kind: FileType,
    mode: u32,
    uid: u32,
    gid: u32,
    two_links: bool,
}

impl From<Stat> for PairMetadata {
    fn from(meta: Stat) -> Self {
        Self {
            id: identity(&meta),
            kind: FileType::from_raw_mode(meta.st_mode),
            mode: meta.st_mode & 0o7777,
            uid: meta.st_uid,
            gid: meta.st_gid,
            two_links: meta.st_nlink == 2,
        }
    }
}

impl Pair {
    fn parse(line: &'static str) -> Option<Self> {
        let (member, rest) = line.split_once(' ')?;
        let (name, kind) = rest.split_once(' ')?;
        let kind = match kind {
            "f" => FileType::RegularFile,
            "p" => FileType::Fifo,
            _ => return None,
        };
        Some(Self { member, name, kind })
    }

    fn verify(self, left: &File, right: &File, uid: u32, gid: u32) -> Result<Option<Identity>> {
        let canonical = stat(right, Path::new(self.name))?;
        let Some(source) = stat(left, Path::new(self.member))? else {
            return if self.retained() || canonical.is_none() {
                Ok(None)
            } else {
                Err(UNKNOWN)
            };
        };
        self.confirm(source.into(), canonical.ok_or(UNKNOWN)?.into(), uid, gid)
            .map(Some)
    }

    fn confirm(self, source: PairMetadata, target: PairMetadata, uid: u32, gid: u32) -> Result<Identity> {
        if self.matches(source, uid, gid) && self.matches(target, uid, gid) && source.id == target.id {
            Ok(source.id)
        } else {
            Err(UNKNOWN)
        }
    }

    fn matches(self, meta: PairMetadata, uid: u32, gid: u32) -> bool {
        meta.kind == self.kind
            && meta.mode == 0o600
            && meta.uid == uid
            && (self.member != "config" || meta.gid == gid)
            && meta.two_links
    }

    fn retained(self) -> bool {
        matches!(self.name, "bridge.toml" | "trace.jsonl")
    }
}

fn pairs() -> Result<Vec<Pair>> {
    let (_, table) = LAB_ADAPTER.split_once("<<'LAB_PAIRS'\n").ok_or(UNKNOWN)?;
    table
        .lines()
        .take_while(|line| *line != "LAB_PAIRS")
        .map(|line| Pair::parse(line).ok_or(UNKNOWN))
        .collect()
}

fn identity(meta: &Stat) -> Identity {
    (meta.st_dev, meta.st_ino)
}

fn stat(dir: &File, path: &Path) -> Result<Option<Stat>> {
    match unix::statat(dir, path, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) => Ok(Some(meta)),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err(UNKNOWN),
    }
}

#[derive(Default, PartialEq, Eq)]
pub(in crate::install) struct LabResidue {
    owner: Option<Identity>,
    entries: Vec<(&'static str, Identity)>,
    uid: u32,
    gid: u32,
    holder: u32,
}

impl LabResidue {
    pub(in crate::install) fn inspect(files: &Files<'_>, private: &File) -> Result<Self> {
        let pairs = pairs()?;
        let Some(owner) = stat(private, Path::new(OWNER))? else {
            for pair in pairs.iter().filter(|pair| !pair.retained()) {
                if stat(private, Path::new(pair.name))?.is_some() {
                    return Err(UNKNOWN);
                }
            }
            return Ok(Self::default());
        };
        let root = unix::fstat(private).map_err(|_| UNKNOWN)?;
        let directory = files::source_dir(private, Path::new(OWNER))?;
        let opened = unix::fstat(&directory).map_err(|_| UNKNOWN)?;
        if identity(&opened) != identity(&owner) || opened.st_uid != root.st_uid || opened.st_mode & 0o7777 != 0o700 {
            return Err(UNKNOWN);
        }
        let mut residue = Self {
            owner: Some(identity(&owner)),
            uid: root.st_uid,
            gid: root.st_gid,
            ..Self::default()
        };
        residue.inspect_entries(&directory, private, &pairs)?;
        let pid = files::read_text(residue.open_pair(private, Path::new("lab-holder.pid"))?, 8)?;
        residue.holder = holder_pid(&pid).ok_or(UNKNOWN)?;
        residue.check_processes(files)?;
        Ok(residue)
    }

    fn inspect_entries(&mut self, owner: &File, private: &File, pairs: &[Pair]) -> Result<()> {
        for member in unix::Dir::read_from(owner).map_err(|_| UNKNOWN)? {
            let member = member.map_err(|_| UNKNOWN)?;
            let name = member.file_name().to_bytes();
            if !matches!(name, b"." | b"..") && !pairs.iter().any(|pair| pair.member.as_bytes() == name) {
                return Err(UNKNOWN);
            }
        }
        for pair in pairs {
            let observed = pair.verify(owner, private, self.uid, self.gid)?;
            match observed {
                Some(id) => self.entries.push((pair.name, id)),
                None if pair.kind == FileType::Fifo => {}
                None => return Err(UNKNOWN),
            }
        }
        Ok(())
    }

    fn check_processes(&self, files: &Files<'_>) -> Result<()> {
        let shell = if cfg!(target_os = "android") {
            "/system/bin/sh"
        } else {
            "/bin/sh"
        };
        let script = format!("{LAB_ADAPTER}\nsetup_lab_process \"$@\"");
        let result = Command::new(shell)
            .args(["-c", &script, "echo-install-lab-observation"])
            .arg(files.path("/proc"))
            .arg(files.path(LEGACY).join(layout::PRIVATE))
            .arg(self.uid.to_string())
            .arg(self.holder.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| UNKNOWN)?;
        if result.success() { Ok(()) } else { Err(UNKNOWN) }
    }

    pub(in crate::install) fn unchanged(&self, files: &Files<'_>, source: &File) -> Result<()> {
        let reopened = super::legacy_dir(files, layout::PRIVATE)?.ok_or(UNKNOWN)?;
        if identity(&unix::fstat(&reopened).map_err(|_| UNKNOWN)?)
            != identity(&unix::fstat(source).map_err(|_| UNKNOWN)?)
            || Self::inspect(files, &reopened)? != *self
        {
            return Err(UNKNOWN);
        }
        Ok(())
    }

    pub(in crate::install) fn skip(&self, name: &Path) -> bool {
        self.owner.is_some()
            && (name == Path::new(OWNER)
                || self
                    .entries
                    .iter()
                    .any(|(entry, _)| !matches!(*entry, "bridge.toml" | "trace.jsonl") && name == Path::new(entry)))
    }

    pub(in crate::install) fn read(&self, dir: &File, path: &Path) -> Result<File> {
        if self.owner.is_some() && matches!(path.to_str(), Some("bridge.toml" | "trace.jsonl")) {
            self.open_pair(dir, path)
        } else {
            files::read_at(dir, path)
        }
    }

    fn open_pair(&self, dir: &File, path: &Path) -> Result<File> {
        let (name, expected) = self
            .entries
            .iter()
            .find(|(name, _)| path == Path::new(name))
            .ok_or(UNKNOWN)?;
        let pair = pairs()?.into_iter().find(|pair| pair.name == *name).ok_or(UNKNOWN)?;
        if pair.kind != FileType::RegularFile {
            return Err(UNKNOWN);
        }
        let options = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(unix::openat(dir, path, options, Mode::empty()).map_err(|_| UNKNOWN)?);
        let meta = PairMetadata::from(unix::fstat(&file).map_err(|_| UNKNOWN)?);
        if pair.matches(meta, self.uid, self.gid) && meta.id == *expected {
            Ok(file)
        } else {
            Err(UNKNOWN)
        }
    }

    pub(in crate::install) fn present(&self) -> bool {
        self.owner.is_some()
    }

    pub(in crate::install) fn bind(&self, mut digest: Sha256) -> Sha256 {
        if let Some((dev, ino)) = self.owner {
            // Every validated member has a fixed kind determined by its exact name.
            digest.update(b"\0PORTOS_ECHO_A2_LAB_RESIDUE_V1\0");
            digest.update(dev.to_be_bytes());
            digest.update(ino.to_be_bytes());
            digest.update(self.holder.to_be_bytes());
            for (name, (dev, ino)) in &self.entries {
                digest.update(name.as_bytes());
                digest.update(b"\0");
                digest.update(dev.to_be_bytes());
                digest.update(ino.to_be_bytes());
            }
        }
        digest
    }
}

fn holder_pid(text: &str) -> Option<u32> {
    let digits = text.strip_suffix('\n')?;
    if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|pid| (1..=4_194_304).contains(pid))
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
    fn private_carry_policy_rejects_invalid_pair_metadata() {
        let pair = Pair::parse("config bridge.toml f").expect("config pair");
        let metadata = PairMetadata {
            id: (1, 42),
            kind: FileType::RegularFile,
            mode: 0o600,
            uid: 9999,
            gid: 9999,
            two_links: true,
        };
        assert_eq!(pair.confirm(metadata, metadata, 9999, 9999), Ok(metadata.id));
        for different in [
            PairMetadata {
                id: (1, 43),
                ..metadata
            },
            PairMetadata {
                id: (2, 42),
                ..metadata
            },
            PairMetadata {
                kind: FileType::Fifo,
                ..metadata
            },
            PairMetadata {
                kind: FileType::Symlink,
                ..metadata
            },
            PairMetadata {
                mode: 0o640,
                ..metadata
            },
            PairMetadata { uid: 0, ..metadata },
            PairMetadata { gid: 0, ..metadata },
            PairMetadata {
                two_links: false,
                ..metadata
            },
        ] {
            assert_eq!(pair.confirm(metadata, different, 9999, 9999), Err(UNKNOWN));
            assert_eq!(pair.confirm(different, metadata, 9999, 9999), Err(UNKNOWN));
        }
    }

    #[test]
    fn private_carry_policy_requires_the_exact_lab_holder_pid_and_pair_kinds() {
        for invalid in ["", "0\n", "0042\n", "+42\n", "42", "42\n\n", "4194305\n"] {
            assert_eq!(holder_pid(invalid), None);
        }
        assert_eq!(holder_pid("42\n"), Some(42));
        assert_eq!(holder_pid("4194304\n"), Some(4_194_304));
        let layout: Vec<_> = pairs()
            .expect("lab pair table")
            .into_iter()
            .map(|pair| (pair.member, pair.name, pair.kind, pair.retained()))
            .collect();
        assert_eq!(
            layout,
            [
                ("config", "bridge.toml", FileType::RegularFile, true),
                ("1", "trace.jsonl", FileType::RegularFile, true),
                ("2", "lab-stdin", FileType::Fifo, false),
                ("3", "lab-holder.pid", FileType::RegularFile, false),
                ("4", "lab-stdout.log", FileType::RegularFile, false),
                ("5", "lab-stderr.log", FileType::RegularFile, false),
            ]
        );
    }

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
