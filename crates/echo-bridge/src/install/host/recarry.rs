//! Carries the fork's credentials again into an A2 release that never ran.
//!
//! A refresh-token chain has one writer. The takeover carried the fork's
//! credentials once, but a fork that ran again afterwards refreshed them, and
//! the A2 copies died. Before such a release signs in, each credential the
//! fork holds in a strictly newer state replaces the A2 copy. The fork's tree
//! stops first, so the copy has exactly one writer. Every last-good copy of a
//! carried credential is dropped before the live copy changes, so a later
//! fallback to last-good cannot bring the dead chain back.
use std::{fs::File, path::Path};

use echo_boot::{Result, layout};
use echo_contracts::secret::Secret;
use rustix::fs::{self as unix, AtFlags, FileType};

use super::super::{
    files::{self, CORE, Files},
    payload, transaction,
};

/// How a credential records its own progress along its chain.
#[derive(Clone, Copy)]
enum Freshness {
    /// `ChatGPT` `auth.json`: the RFC 3339 UTC `last_refresh`.
    Refreshed,
    /// Port OS `grant.json`: the monotonic `grant_generation`.
    Generation,
}

/// Each credential the fork carried, by directory and file in the private directory.
const CREDENTIALS: [(&str, &str, Freshness); 2] = [
    ("codex-home", "auth.json", Freshness::Refreshed),
    ("portos", "grant.json", Freshness::Generation),
];
const LIMIT: u64 = 1024 * 1024;
const TEMPORARY: &str = ".credential-carry";

/// `ensure-signin`: re-carry first, so the status check sees the live chain,
/// and sign in only when status fails.
pub(in crate::install) fn ensure_signin(
    recarry: impl FnOnce() -> Result<usize>,
    mut child: impl FnMut(&'static str) -> Result<bool>,
) -> Result<()> {
    recarry()?;
    if child("status")? || child("signin")? {
        Ok(())
    } else {
        Err("account operation failed")
    }
}

/// Replaces each A2 credential the fork holds newer; returns how many.
/// `stop_fork` stops the fork's tree and returns how many processes it signalled.
pub(in crate::install) fn run(
    files: &Files<'_>,
    receipt: &transaction::Receipt,
    a2: &File,
    mut stop_fork: impl FnMut() -> Result<usize>,
) -> Result<usize> {
    if !transaction::repair::first_release(files, receipt)? {
        return Ok(0);
    }
    let Some(fork) = payload::legacy_dir(files, layout::PRIVATE)? else {
        return Ok(0);
    };
    if newer(a2, &fork)?.is_empty() {
        return Ok(0);
    }
    stop_fork()?;
    // The fork may have refreshed until it stopped: decide on what it left.
    let carried = newer(a2, &fork)?;
    for (directory, leaf, bytes) in &carried {
        forget(a2, directory, leaf)?;
        replace(files, a2, directory, leaf, bytes)?;
    }
    if stop_fork()? != 0 {
        return Err("fork restarted during credential carry");
    }
    Ok(carried.len())
}

type Carry = (&'static str, &'static str, Secret<String>);

fn newer(a2: &File, fork: &File) -> Result<Vec<Carry>> {
    let mut carry = Vec::new();
    for (directory, leaf, freshness) in CREDENTIALS {
        let (Some(ours), Some(theirs)) = (read(a2, directory, leaf)?, read(fork, directory, leaf)?) else {
            continue;
        };
        let ahead = position(ours.expose(), freshness)
            .zip(position(theirs.expose(), freshness))
            .is_some_and(|(ours, theirs)| theirs > ours);
        if ahead {
            carry.push((directory, leaf, theirs));
        }
    }
    Ok(carry)
}

/// How far along its chain a credential is; `None` when it does not say.
fn position(text: &str, freshness: Freshness) -> Option<u128> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    match freshness {
        Freshness::Refreshed => value["last_refresh"].as_str().and_then(instant),
        Freshness::Generation => value["grant_generation"].as_u64().map(u128::from),
    }
}

/// `YYYY-MM-DDTHH:MM:SS[.f{1,9}]Z` (UTC, as Codex writes it) as one number that orders like the time.
fn instant(text: &str) -> Option<u128> {
    let text = text.strip_suffix('Z')?;
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let shape = whole.len() == 19
        && whole.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 => byte == b':',
            _ => byte.is_ascii_digit(),
        });
    if !shape || fraction.len() > 9 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) || text.ends_with('.') {
        return None;
    }
    let digits: String = whole.chars().filter(char::is_ascii_digit).collect();
    let mut nanos = fraction.to_owned();
    while nanos.len() < 9 {
        nanos.push('0');
    }
    format!("{digits}{nanos}").parse().ok()
}

/// A regular file one directory below `dir`; `None` when either is absent.
fn read(dir: &File, directory: &str, leaf: &str) -> Result<Option<Secret<String>>> {
    let Some(parent) = child_dir(dir, directory)? else {
        return Ok(None);
    };
    match unix::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => files::read_text(files::read_at(&parent, Path::new(leaf))?, LIMIT).map(|text| Some(Secret::new(text))),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err("inspect carried credential"),
    }
}

/// A real directory below `dir`, never a link; `None` when absent.
fn child_dir(dir: &File, name: &str) -> Result<Option<File>> {
    match unix::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(meta) if FileType::from_raw_mode(meta.st_mode) == FileType::Directory => {
            files::source_dir(dir, Path::new(name)).map(Some)
        }
        Ok(_) => Err("unsafe credential directory"),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err("inspect credential directory"),
    }
}

/// Drops the credential from `last-good/current` and every dated generation.
/// Operator snapshots are left alone, as the bridge itself does.
fn forget(a2: &File, directory: &str, leaf: &str) -> Result<()> {
    let Some(last_good) = child_dir(a2, "last-good")? else {
        return Ok(());
    };
    for entry in unix::Dir::read_from(&last_good).map_err(|_| "read last-good sets")? {
        let entry = entry.map_err(|_| "read last-good set")?;
        let Ok(name) = entry.file_name().to_str() else { continue };
        if name != "current" && !name.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let Some(set) = child_dir(&last_good, name)? else {
            continue;
        };
        let Some(parent) = child_dir(&set, directory)? else {
            continue;
        };
        match unix::unlinkat(&parent, leaf, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => (),
            Err(_) => return Err("drop last-good credential"),
        }
        parent.sync_all().map_err(|_| "sync last-good set")?;
    }
    Ok(())
}

/// Writes owner-only under the installer's work directory, then renames over the A2 copy.
fn replace(files: &Files<'_>, a2: &File, directory: &str, leaf: &str, bytes: &Secret<String>) -> Result<()> {
    let target = child_dir(a2, directory)?.ok_or("carried credential directory missing")?;
    let work = files.path("/data/local/echo/bin/.install");
    let root = files.protected(&work)?;
    let temporary = work.join(TEMPORARY);
    files::remove(&temporary)?;
    let result = files
        .write(&temporary, bytes.expose().as_bytes(), CORE, 0o600)
        .and_then(|()| {
            unix::renameat(&root, TEMPORARY, &target, leaf).map_err(|_| "replace carried credential")?;
            target.sync_all().map_err(|_| "sync carried credential")
        });
    files::remove(&temporary).and(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_order_like_the_times_they_name() {
        let parsed = |text| instant(text).expect(text);
        assert!(parsed("2026-12-03T12:04:31Z") > parsed("2026-11-23T12:06:59.999999999Z"));
        assert!(parsed("2026-12-03T12:04:31.5Z") > parsed("2026-12-03T12:04:31.123456Z"));
        assert_eq!(
            parsed("2026-12-03T12:04:31.1Z"),
            parsed("2026-12-03T12:04:31.100000000Z")
        );
        for invalid in [
            "",
            "2026-12-03T12:04:31", // lint-rules: allow-literal timestamp, not a network address
            "2026-12-03 12:04:31Z",
            "2026-12-03T12:04:31.Z",
            "2026-12-03T12:04:31.1234567890Z",
            "2026-12-03T12:04:31+01:00", // lint-rules: allow-literal timestamp, not a network address
            "26-12-03T12:04:31Z",
        ] {
            assert_eq!(instant(invalid), None, "{invalid}");
        }
        assert_eq!(position(r#"{"grant_generation":7}"#, Freshness::Generation), Some(7));
        assert_eq!(position(r#"{"last_refresh":null}"#, Freshness::Refreshed), None);
        assert_eq!(position("not json", Freshness::Generation), None);
    }
}
