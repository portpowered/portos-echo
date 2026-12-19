//! Release integrity checks happen before adb discovery, including offline input.
use crate::{Failure, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

mod archive;
pub(crate) use archive::snapshot_archive;

// The release manifest includes the redistributed dependencies' full attribution inventory.
pub(crate) const MANIFEST_LIMIT: u64 = 1024 * 1024;

pub const REQUIRED: &[&str] = &[
    "bin/echo-bridge",
    "bin/cacert.pem",
    "apk/echo-screen.apk",
    "scripts/echo-install.sh",
    "scripts/echo-install-release.sh",
    "scripts/echo-install-setup.sh",
    "examples/bridge.echo.toml",
    "examples/prompts/voice.md",
    "examples/prompts/runner.md",
    "LICENSE",
    "NOTICE",
    "licenses/codex/LICENSE",
    "licenses/codex/NOTICE",
    "licenses/ca/MPL-2.0.txt",
    "licenses/ca/NOTICE",
];

/// The screen packs a release carries, which setup installs over adb
/// (`install::packs`): `screenpacks/<name>-<version>.screenpack.tar.gz`.
pub(crate) const SCREEN_PACKS: &str = "screenpacks/";

pub(crate) const LEGACY_MEMBERS: &[&str] = &[
    "apk/echo-screen.apk",
    "scripts/echo-install.sh",
    "scripts/echo-install-release.sh",
    "scripts/echo-install-setup.sh",
];

#[must_use]
pub fn digest(bytes: &[u8]) -> String {
    hex_digest(&Sha256::digest(bytes))
}

pub(crate) fn hex_digest(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(64);
    for byte in bytes {
        let _ = write!(result, "{byte:02x}");
    }
    result
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Require one exact, strict selected entry; no basename or substring matching.
/// # Errors
/// Rejects missing, malformed or duplicated entries with a fixed category.
pub fn selected_checksum(sums: &str, name: &str) -> Result<String> {
    let mut selected = None;
    for line in sums.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        if parts
            .get(1)
            .is_some_and(|entry| *entry == name || entry.strip_prefix('*') == Some(name))
        {
            let expected = format!("{}  {name}", parts[0]);
            if selected.is_some() || !valid_digest(parts[0]) || line != expected {
                return Err(Failure("invalid_checksum"));
            }
            selected = Some(parts[0].to_owned());
        }
    }
    selected.ok_or(Failure("invalid_checksum"))
}

#[derive(Deserialize)]
struct Manifest {
    format: u32,
    version: String,
    files: BTreeMap<String, String>,
    components: Option<Components>,
}

#[derive(Deserialize)]
struct Components {
    echo_screen: Screen,
}

#[derive(Deserialize)]
struct Screen {
    sha256: Option<String>,
}

pub struct OfflineBundle {
    pub root: PathBuf,
    pub version: String,
    pub(crate) native: bool,
}

/// Validate and snapshot the entire tree before any device effect.
/// # Errors
/// Rejects unsafe members, missing files, unsupported manifests and wrong hashes.
pub fn offline(directory: &Path, snapshot: PathBuf) -> Result<OfflineBundle> {
    let root = directory.canonicalize().map_err(|_| Failure("invalid_bundle"))?;
    let manifest_path = root.join("MANIFEST");
    regular(&manifest_path)?;
    let mut encoded = Vec::new();
    File::open(&manifest_path)
        .and_then(|file| file.take(MANIFEST_LIMIT + 1).read_to_end(&mut encoded))
        .map_err(|_| Failure("invalid_bundle"))?;
    let manifest = read_manifest(&encoded)?;
    let mut observed = BTreeMap::new();
    inspect(&root, &root, &snapshot, &mut observed)?;
    if observed != manifest.files {
        return Err(Failure("manifest_mismatch"));
    }
    write_member(&snapshot.join("MANIFEST"), &encoded)?;
    Ok(OfflineBundle {
        root: snapshot,
        version: manifest.version,
        native: manifest.format == 2,
    })
}

fn read_manifest(encoded: &[u8]) -> Result<Manifest> {
    if encoded.len() as u64 > MANIFEST_LIMIT {
        return Err(Failure("invalid_bundle"));
    }
    let manifest: Manifest = serde_json::from_slice(encoded).map_err(|_| Failure("invalid_bundle"))?;
    let native = manifest.format == 2;
    if !matches!(manifest.format, 1 | 2)
        || !REQUIRED.iter().all(|name| {
            if native && LEGACY_MEMBERS.contains(name) {
                !manifest.files.contains_key(*name)
            } else {
                manifest.files.contains_key(*name)
            }
        })
        || (native
            && !manifest
                .components
                .as_ref()
                .and_then(|component| component.echo_screen.sha256.as_deref())
                .is_some_and(valid_digest))
    {
        return Err(Failure("invalid_bundle"));
    }
    let version = crate::cli::version(&manifest.version)?;
    if version != manifest.version {
        return Err(Failure("invalid_bundle"));
    }
    Ok(manifest)
}

fn regular(path: &Path) -> Result<()> {
    if !fs::symlink_metadata(path)
        .map_err(|_| Failure("invalid_bundle"))?
        .file_type()
        .is_file()
    {
        return Err(Failure("unsafe_bundle_member"));
    }
    Ok(())
}

fn inspect(root: &Path, directory: &Path, snapshot: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(directory).map_err(|_| Failure("invalid_bundle"))? {
        let entry = entry.map_err(|_| Failure("invalid_bundle"))?;
        let path = entry.path();
        let name = path
            .strip_prefix(root)
            .map_err(|_| Failure("invalid_bundle"))?
            .to_str()
            .ok_or(Failure("unsafe_bundle_member"))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if !safe_name(&name) {
            return Err(Failure("unsafe_bundle_member"));
        }
        let kind = entry.file_type().map_err(|_| Failure("invalid_bundle"))?;
        if kind.is_dir() {
            inspect(root, &path, snapshot, files)?;
        } else {
            regular(&path)?;
            if !allowed_file(&name) {
                return Err(Failure("unsafe_bundle_member"));
            }
            if name != "MANIFEST" {
                let bytes = fs::read(path).map_err(|_| Failure("invalid_bundle"))?;
                write_member(&snapshot.join(&name), &bytes)?;
                files.insert(name, digest(&bytes));
            }
        }
    }
    Ok(())
}

fn write_member(path: &Path, bytes: &[u8]) -> Result<()> {
    new_member(path)?
        .write_all(bytes)
        .map_err(|_| Failure("temporary_files_failed"))
}

fn new_member(path: &Path) -> Result<File> {
    let parent = path.parent().ok_or(Failure("temporary_files_failed"))?;
    fs::create_dir_all(parent).map_err(|_| Failure("temporary_files_failed"))?;
    File::create_new(path).map_err(|_| Failure("temporary_files_failed"))
}

#[must_use]
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"_./-".contains(&c))
}

fn allowed_file(name: &str) -> bool {
    name == "MANIFEST" || REQUIRED.contains(&name) || name.starts_with("licenses/") || screen_pack(name)
}

/// One pack archive directly under `screenpacks/`.
pub(crate) fn screen_pack(name: &str) -> bool {
    name.strip_prefix(SCREEN_PACKS)
        .and_then(|file| file.strip_suffix(".screenpack.tar.gz"))
        .is_some_and(|stem| !stem.is_empty() && !stem.contains('/'))
        && safe_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_lf_and_crlf_match_and_duplicates_fail() -> Result<()> {
        let hash = digest(b"release");
        for ending in ["\n", "\r\n"] {
            let line = format!("{hash}  echo-0.2.0-armv7.tar.gz{ending}");
            assert_eq!(selected_checksum(&line, "echo-0.2.0-armv7.tar.gz")?, hash);
            assert_eq!(
                selected_checksum(&line.repeat(2), "echo-0.2.0-armv7.tar.gz"),
                Err(Failure("invalid_checksum"))
            );
        }
        Ok(())
    }

    #[test]
    fn checksum_is_strict_about_selected_entry() {
        let hash = digest(b"release");
        for sums in [
            format!("{hash} *asset"),
            format!("{hash} asset"),
            format!("{hash}  asset extra"),
            format!("{}  asset", hash.to_uppercase()),
            "bad  asset".to_owned(),
            format!("{hash}  other"),
        ] {
            assert_eq!(selected_checksum(&sums, "asset"), Err(Failure("invalid_checksum")));
        }
    }

    #[test]
    fn member_paths_reject_shell_and_traversal_syntax() {
        for name in ["../bin/x", "/bin/x", "a//b", "a/./b", "a/../b", "a\\b", "a;id", "a\nb"] {
            assert!(!safe_name(name));
        }
        assert!(safe_name("licenses/echo/0123/LICENSE-MIT"));
    }

    #[test]
    fn bundle_members_include_carried_screen_packs_only() {
        assert!(allowed_file("screenpacks/claudia-0.1.0.screenpack.tar.gz"));
        for name in [
            "screenpacks/.screenpack.tar.gz",
            "screenpacks/a/b.screenpack.tar.gz",
            "screenpacks/claudia.tar.gz",
            "screenpacks/../claudia.screenpack.tar.gz",
            "packs/claudia.screenpack.tar.gz",
        ] {
            assert!(!allowed_file(name), "{name}");
        }
    }
}
