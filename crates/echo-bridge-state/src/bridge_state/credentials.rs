//! The app server's MCP OAuth credential file, `<codex_home>/.credentials.json`.
//! Codex resolves `<codex_home>` from `CODEX_HOME` (else `~/.codex`), which the
//! bridge sets to the configured `codex.home` before Codex starts (`codex_env`,
//! installed by `codex_host::prepare_codex_env`); every caller here is given
//! that home.
//! Codex keys each entry `"{server_name}|{16 hex}"` in a sorted map and writes
//! it as compact JSON. The bridge only ever removes a server's entries: on
//! disconnect, and before a sign-in so the client registers again with the
//! current redirect (design section 6). Other entries keep their exact bytes.
use crate::Error;
use serde_json::value::RawValue;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

const FILE: &str = ".credentials.json";
/// Codex's file holds a handful of tokens; anything far larger is not its file.
const FILE_MAX: u64 = 1024 * 1024;

/// The token file inside a Codex home.
#[must_use]
pub fn file(codex_home: &Path) -> PathBuf {
    codex_home.join(FILE)
}

/// Move the token file an earlier build let Codex write to `legacy_home`
/// (`~/.codex`, as no `CODEX_HOME` was set) into `codex_home`, once. Only when
/// `codex_home` is an existing directory (reserved by an earlier run) without a
/// token file of its own, the two are different directories, and the old file
/// is a regular file holding a JSON map. Returns whether it moved.
///
/// # Errors
/// An unreadable or malformed old file, or a failed write or removal.
pub fn adopt_legacy(legacy_home: &Path, codex_home: &Path) -> Result<bool, Error> {
    let target = file(codex_home);
    let home_ready = std::fs::symlink_metadata(codex_home).is_ok_and(|meta| meta.is_dir());
    if !home_ready || std::fs::symlink_metadata(&target).is_ok() {
        return Ok(false);
    }
    if let (Ok(legacy), Ok(home)) = (legacy_home.canonicalize(), codex_home.canonicalize())
        && legacy == home
    {
        return Ok(false);
    }
    let source = file(legacy_home);
    let Some(bytes) = read(&source)? else {
        return Ok(false);
    };
    serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(&bytes).map_err(|_| Error::Decode)?;
    crate::bridge_state::store_io::write_atomic(&target, &bytes, 0o600).map_err(|_| Error::Unavailable)?;
    std::fs::remove_file(&source).map_err(|_| Error::Unavailable)?;
    Ok(true)
}

/// Rewrite the file without `name`'s entries (atomic, 0600) and return how
/// many went. A missing file, or no entry for `name`, leaves it untouched.
///
/// # Errors
/// An unreadable, oversized or malformed file, or a failed write.
pub fn remove_server_tokens(codex_home: &Path, name: &str) -> Result<u32, Error> {
    let path = file(codex_home);
    let Some(bytes) = read(&path)? else {
        return Ok(0);
    };
    let mut entries: BTreeMap<String, Box<RawValue>> = serde_json::from_slice(&bytes).map_err(|_| Error::Decode)?;
    let before = entries.len();
    entries.retain(|key, value| !owned_by(key, value, name));
    let removed = u32::try_from(before - entries.len()).map_err(|_| Error::Decode)?;
    if removed == 0 {
        return Ok(0);
    }
    let text = serde_json::to_string(&entries).map_err(|_| Error::Decode)?;
    crate::bridge_state::store_io::write_atomic(&path, text.as_bytes(), 0o600).map_err(|_| Error::Unavailable)?;
    Ok(removed)
}

/// Whether `name` has any stored entry.
#[must_use]
pub fn has_server_tokens(codex_home: &Path, name: &str) -> bool {
    let Ok(Some(bytes)) = read(&file(codex_home)) else {
        return false;
    };
    serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(&bytes)
        .is_ok_and(|entries| entries.iter().any(|(key, value)| owned_by(key, value, name)))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::Unavailable),
        Ok(meta) if !meta.is_file() || meta.len() > FILE_MAX => return Err(Error::Unavailable),
        Ok(_) => (),
    }
    std::fs::read(path).map(Some).map_err(|_| Error::Unavailable)
}

#[derive(serde::Deserialize)]
struct Entry {
    server_name: Option<String>,
}

/// The key's server part, or the entry's own `server_name`, is `name`.
fn owned_by(key: &str, value: &RawValue, name: &str) -> bool {
    if key.rsplit_once('|').is_some_and(|(server, _)| server == name) {
        return true;
    }
    serde_json::from_str::<Entry>(value.get()).is_ok_and(|entry| entry.server_name.as_deref() == Some(name))
}
