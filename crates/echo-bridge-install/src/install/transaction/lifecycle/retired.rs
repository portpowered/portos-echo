//! Frees the shared assets that only releases before the bridge-only release
//! (#461) run with, once no release a supervisor may start still needs one.
//!
//! A slot carries no manifest, so a release is classified by its own bytes: a
//! release that carries a bridge-only marker never starts `codex-app-server`.
//! A release with no marker, or one that cannot be read, may need it.
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

use super::{Files, Paths, ROOT, Result, files, layout, payload::RETIRED_ASSETS};

/// Byte strings only a bridge-only release carries. The first is this
/// installer's marker: every release from this change on carries it, because
/// the sweep searches for it. The second is the manifest refusal the installer
/// gained in the bridge-only release itself (#461), so update 5 and every
/// release between #461 and the marker match. Update 4 and earlier carry
/// neither.
pub(in crate::install) const BRIDGE_ONLY: [&[u8]; 2] = [
    b"PORTOS_ECHO_A2_BRIDGE_ONLY_RELEASE_V1",
    b"install manifest lists a retired member",
];
/// What the last sweep freed, one `name=bytes` line per asset, beside the
/// receipt. The receipt itself stays as it is: an older `bin/boot` runs
/// rollback and uninstall and refuses unknown receipt fields.
pub(in crate::install) const RECORD: &str = "retired-assets";
/// Every name in `bin` that holds a release a supervisor may start.
const RELEASES: [&str; 3] = [layout::CURRENT, layout::PREVIOUS, layout::BOOT];
const CHUNK: usize = 1 << 20;

/// Removes the retired assets when no release in `bin` needs them, and records
/// the bytes freed. Runs only after a rotation committed its receipt and
/// re-linked `bin/boot`, so a crash at any point here leaves at most an asset
/// that the next rotation frees. Returns the bytes freed.
pub(super) fn sweep(files: &Files<'_>, p: &Paths) -> Result<u64> {
    let mut present = Vec::new();
    for name in RETIRED_ASSETS {
        match fs::symlink_metadata(p.bin.join(name)) {
            Ok(meta) => present.push((name, meta.len())),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(_) => return Err("inspect retired asset"),
        }
    }
    if present.is_empty() || needed(files, &p.bin) {
        return Ok(0);
    }
    let mut record = String::new();
    let mut freed = 0_u64;
    for (name, bytes) in present {
        super::rotation::fault()?;
        files::remove(&p.bin.join(name))?;
        freed = freed.saturating_add(bytes);
        writeln!(record, "{name}={bytes}").map_err(|_| "encode retired asset record")?;
    }
    let staged = p.work.join(format!("{RECORD}.new"));
    files::remove(&staged)?;
    files.write(&staged, record.as_bytes(), ROOT, 0o600)?;
    files::rename(&staged, &p.work.join(RECORD))?;
    Ok(freed)
}

/// Whether any release a supervisor may start can need a retired asset: one
/// without a bridge-only marker, or one this installer cannot read or trust.
pub(in crate::install) fn needed(files: &Files<'_>, bin: &Path) -> bool {
    let mut seen = BTreeSet::new();
    RELEASES.iter().any(|name| {
        let path = bin.join(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) => return error.kind() != ErrorKind::NotFound,
        };
        // `boot` is a second link to a slot; one file is judged once.
        seen.insert((meta.dev(), meta.ino())) && !files.trusted_file(&path).and_then(bridge_only).unwrap_or(false)
    })
}

/// Whether the release carries a bridge-only marker anywhere in its bytes.
pub(in crate::install) fn bridge_only(mut release: File) -> Result<bool> {
    let overlap = BRIDGE_ONLY
        .iter()
        .map(|marker| marker.len())
        .max()
        .unwrap_or(1)
        .saturating_sub(1);
    let mut window = vec![0; CHUNK];
    let mut kept = 0;
    loop {
        let read = release
            .read(&mut window[kept..])
            .map_err(|_| "read installed release")?;
        if read == 0 {
            return Ok(false);
        }
        let end = kept + read;
        if BRIDGE_ONLY.iter().any(|marker| contains(&window[..end], marker)) {
            return Ok(true);
        }
        kept = end.min(overlap);
        window.copy_within(end - kept..end, 0);
    }
}

fn contains(haystack: &[u8], marker: &[u8]) -> bool {
    let Some((&first, rest)) = marker.split_first() else {
        return false;
    };
    let mut from = 0;
    while let Some(offset) = haystack[from..].iter().position(|&byte| byte == first) {
        let start = from + offset + 1;
        if haystack.get(start..start + rest.len()) == Some(rest) {
            return true;
        }
        from = start;
    }
    false
}
