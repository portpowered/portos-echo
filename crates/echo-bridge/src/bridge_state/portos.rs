//! The grant owner's durable recovery fence, outside all replaceable state sets.
use super::{Item, STORE, Store, emit, layout::Layout, store_io};
use crate::bridge_trace::Trace;
use echo_config::{BridgeConfig, McpAuth};
use echo_contracts::secret::Secret;
use echo_mcp_auth::{AuthError, AuthOptions, GrantBackup, GrantRecord, LinkClient};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
const GRANT: &str = "grant.json";

#[derive(PartialEq, Eq)]
pub(super) struct Binding {
    path: PathBuf,
    resource: String,
    client_id: Option<String>,
}

impl Binding {
    pub(super) fn new(config: &BridgeConfig) -> Option<Self> {
        let mcp = &config.mcp;
        let server = mcp
            .server
            .first()
            .filter(|server| server.auth == McpAuth::PortosDeviceCode)?;
        Some(Self {
            path: std::path::absolute(mcp.state_dir.as_ref()?).ok()?.join(GRANT),
            resource: server.url.clone(),
            client_id: mcp.client_id.clone(),
        })
    }

    fn matches(&self, record: &GrantRecord) -> bool {
        record.resource == self.resource && self.client_id.as_ref().is_none_or(|id| *id == record.client_id)
    }

    fn scope(&self) -> String {
        let destination = self
            .path
            .parent()
            .and_then(|dir| fs::canonicalize(dir).ok())
            .map(|dir| dir.join(GRANT));
        let path = digest(
            destination
                .as_deref()
                .unwrap_or(&self.path)
                .as_os_str()
                .as_encoded_bytes(),
        );
        let resource = digest(self.resource.as_bytes());
        let client = self
            .client_id
            .as_ref()
            .map_or_else(String::new, |id| digest(id.as_bytes()));
        digest(format!("{path}:{resource}:{client}").as_bytes())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Blocked,
    Eligible,
    Staged,
    Attempted,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    version: u8,
    generation: u64,
    state: Status,
    #[serde(deserialize_with = "required_digest")]
    grant_sha256: Option<String>,
}

fn required_digest<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(input)
}

impl Guard {
    fn blocked(generation: u64) -> Self {
        Self {
            version: 1,
            generation,
            state: Status::Blocked,
            grant_sha256: None,
        }
    }

    fn read(layout: &Layout) -> Option<Self> {
        let scope = layout.portos.as_ref()?.scope();
        let active = Self::read_at(layout, &guard_path(layout));
        let active_scope = read_scope(layout).ok().flatten();
        if active.is_some() && active_scope.as_deref() == Some(&scope) {
            return active;
        }
        let retained = Self::read_at(layout, &retained_guard_path(layout, &scope))?;
        // A missing active record can interrupt a store switch. Keep prior
        // fences effective, but require a valid active binding for recovery.
        match (active.is_some() && active_scope.is_some(), retained.state) {
            (true, _) | (_, Status::Blocked | Status::Attempted) => Some(retained),
            (false, Status::Staged) => Some(Self::blocked(retained.generation)),
            (false, Status::Eligible) => None,
        }
    }

    fn read_at(layout: &Layout, path: &Path) -> Option<Self> {
        let bytes = read_backup(layout, path).ok()??;
        let guard: Self = serde_json::from_slice(&bytes).ok()?;
        let digest_valid = match &guard.grant_sha256 {
            Some(digest) => guard.state != Status::Blocked && valid_digest(digest),
            None => guard.state == Status::Blocked,
        };
        (guard.version == 1 && digest_valid).then_some(guard)
    }

    fn save(&self, layout: &Layout) -> io::Result<()> {
        let scope = layout.portos.as_ref().ok_or(io::ErrorKind::NotFound)?.scope();
        let path = guard_path(layout);
        let previous_scope = read_scope(layout)?;
        if previous_scope.as_deref() != Some(&scope) {
            if let Some(previous_scope) = previous_scope
                && let Some(previous) = Self::read_at(layout, &path)
            {
                write_metadata(
                    layout,
                    &retained_guard_path(layout, &previous_scope),
                    &serde_json::to_vec(&previous)?,
                )?;
            }
            // Archive before clearing the active row. Publish the binding only
            // after the old row is durably absent, so a crash cannot rebind it.
            store_io::check_parents(&layout.private, &path)?;
            store_io::directory(&layout.last_good())?;
            match fs::remove_file(&path) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
            sync_directories(&path, &layout.private)?;
            write_metadata(layout, &scope_path(layout), scope.as_bytes())?;
        }
        write_metadata(layout, &path, &serde_json::to_vec(self)?)
    }

    fn matches(&self, bytes: &[u8], generation: Option<u64>) -> bool {
        generation == Some(self.generation) && self.grant_sha256.as_deref() == Some(digest(bytes).as_str())
    }
}

fn valid_digest(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn digest(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(64);
    for byte in store_io::digest(bytes) {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

fn guard_path(layout: &Layout) -> PathBuf {
    layout.last_good().join("portos-freshness.json")
}

fn scope_path(layout: &Layout) -> PathBuf {
    layout.last_good().join("portos-freshness.scope")
}

fn read_scope(layout: &Layout) -> io::Result<Option<String>> {
    Ok(read_backup(layout, &scope_path(layout))?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|scope| valid_digest(scope)))
}

fn retained_guard_path(layout: &Layout, scope: &str) -> PathBuf {
    layout.last_good().join(format!("portos-fence-{scope}.json"))
}

fn write_metadata(layout: &Layout, path: &Path, bytes: &[u8]) -> io::Result<()> {
    store_io::check_parents(&layout.private, path)?;
    store_io::write_atomic(path, bytes, 0o600)?;
    store_io::adopt(path, &layout.private)?;
    sync_directories(path, &layout.private)
}

fn read_backup(layout: &Layout, path: &Path) -> io::Result<Option<Vec<u8>>> {
    store_io::check_parents(&layout.private, path)?;
    store_io::read_file(path)
}

fn sync_directories(file: &Path, root: &Path) -> io::Result<()> {
    let root = std::path::absolute(root)?;
    let file = std::path::absolute(file)?;
    for dir in file.ancestors().skip(1) {
        fs::File::open(dir)?.sync_all()?;
        if dir == root {
            break;
        }
    }
    Ok(())
}

pub(super) fn key(layout: &Layout) -> Option<String> {
    Some(format!("{}/{GRANT}", layout.entry(Item::PortosGrant)?.key))
}

fn saved_binding(bytes: &[u8]) -> Option<Binding> {
    let config = std::str::from_utf8(bytes).ok()?;
    Binding::new(&BridgeConfig::from_toml_str(config).ok()?)
}

fn current_binding(layout: &Layout) -> Option<Binding> {
    saved_binding(&read_backup(layout, &layout.current().join("bridge.toml")).ok()??)
}

enum Policy {
    Current,
    Older,
    Unlinked,
    Unverified,
    Restore(Guard),
}

fn policy(layout: &Layout, binding: &Binding, candidate: &[u8], live: Option<&[u8]>) -> Policy {
    let live_record = live.and_then(|bytes| GrantRecord::read(bytes).ok());
    if live_record.as_ref().is_some_and(|record| !record.linked) {
        return Policy::Unlinked;
    }
    let Ok(copy) = GrantRecord::read(candidate) else {
        return Policy::Unverified;
    };
    if !copy.linked || !binding.matches(&copy) {
        return Policy::Unverified;
    }
    if let Some(current) = live_record {
        if live == Some(candidate) {
            return Policy::Current;
        }
        if copy
            .generation
            .zip(current.generation)
            .is_some_and(|(copy, live)| copy < live)
        {
            return Policy::Older;
        }
        return Policy::Unverified;
    }
    match Guard::read(layout) {
        Some(guard)
            if guard.state == Status::Eligible
                && guard.matches(candidate, copy.generation)
                && current_binding(layout).as_ref() == Some(binding) =>
        {
            Policy::Restore(guard)
        }
        _ => Policy::Unverified,
    }
}

pub(super) enum Offline {
    Current,
    Skipped(&'static str),
    Staged,
}

pub(super) fn restore_offline(layout: &Layout, active: &Layout, candidate: &[u8]) -> io::Result<Offline> {
    let Some(binding) = layout
        .portos
        .as_ref()
        .filter(|binding| active.portos.as_ref() == Some(*binding))
    else {
        return Ok(Offline::Skipped("freshness unverified"));
    };
    let live = store_io::read_file(&binding.path)?;
    Ok(match policy(layout, binding, candidate, live.as_deref()) {
        Policy::Current => Offline::Current,
        Policy::Older => Offline::Skipped("older than live"),
        Policy::Unlinked => Offline::Skipped("relink required"),
        Policy::Unverified => Offline::Skipped("freshness unverified"),
        Policy::Restore(guard) => {
            stage(layout, binding, guard, candidate)?;
            store_io::adopt(&binding.path, &layout.private)?;
            Offline::Staged
        }
    })
}

fn stage(layout: &Layout, binding: &Binding, mut guard: Guard, bytes: &[u8]) -> io::Result<Guard> {
    guard.state = Status::Staged;
    guard.save(layout)?;
    store_io::write_atomic(&binding.path, bytes, 0o600)?;
    sync_directories(&binding.path, &layout.private)?;
    Ok(guard)
}

pub(crate) struct Backup {
    store: &'static Store,
    trace: Trace,
}

#[derive(PartialEq, Eq)]
pub(crate) enum Boot {
    Ordinary,
    Confirm,
    Discard,
}

impl Backup {
    pub(crate) fn new(options: &AuthOptions<LinkClient>, trace: &Trace) -> Option<Self> {
        let store = STORE.get()?;
        let binding = store.layout.portos.as_ref()?;
        let client_id = match &options.client_id {
            LinkClient::Explicit(id) => Some(id),
            LinkClient::Automatic { .. } => None,
        };
        if binding.path != std::path::absolute(&options.storage_dir).ok()?.join(GRANT)
            || binding.resource != options.resource_url
            || binding.client_id.as_ref() != client_id
        {
            return None;
        }
        Some(Self {
            store,
            trace: trace.clone(),
        })
    }

    pub(crate) fn prepare(&self) -> io::Result<(Boot, Option<u64>)> {
        let layout = &self.store.layout;
        let Some(guard) = Guard::read(layout) else {
            return Ok((Boot::Ordinary, None));
        };
        let generation = Some(guard.generation);
        let Some(binding) = &layout.portos else {
            return Ok((Boot::Ordinary, generation));
        };
        let live = store_io::read_file(&binding.path)?;
        let record = live.as_deref().and_then(|bytes| GrantRecord::read(bytes).ok());
        let outcome = match guard.state {
            Status::Blocked | Status::Attempted
                if record.as_ref().is_some_and(|record| {
                    record.linked && binding.matches(record) && record.generation <= generation
                }) =>
            {
                Boot::Discard
            }
            Status::Blocked | Status::Attempted => Boot::Ordinary,
            Status::Staged => Self::staged(layout, binding, guard, live.as_deref())?,
            Status::Eligible => Self::eligible(layout, binding, live.as_deref())?,
        };
        Ok((outcome, generation))
    }

    fn staged(layout: &Layout, binding: &Binding, mut guard: Guard, live: Option<&[u8]>) -> io::Result<Boot> {
        let Some(bytes) = live else { return Ok(Boot::Ordinary) };
        let Ok(record) = GrantRecord::read(bytes) else {
            return Ok(Boot::Ordinary);
        };
        if !record.linked || !binding.matches(&record) {
            return Ok(Boot::Ordinary);
        }
        if guard.matches(bytes, record.generation) {
            guard.state = Status::Attempted;
            guard.save(layout)?;
            Ok(Boot::Confirm)
        } else if record.generation <= Some(guard.generation) {
            Ok(Boot::Discard)
        } else {
            Ok(Boot::Ordinary)
        }
    }

    fn eligible(layout: &Layout, binding: &Binding, live: Option<&[u8]>) -> io::Result<Boot> {
        let Some(key) = key(layout) else {
            return Ok(Boot::Ordinary);
        };
        let Some(candidate) = read_backup(layout, &layout.current().join(key)).ok().flatten() else {
            return Ok(Boot::Ordinary);
        };
        if let Policy::Restore(guard) = policy(layout, binding, &candidate, live) {
            let guard = stage(layout, binding, guard, &candidate)?;
            return Self::staged(layout, binding, guard, Some(&candidate));
        }
        Ok(Boot::Ordinary)
    }

    fn copy(&self, generation: u64, bytes: &[u8]) -> io::Result<()> {
        let _updates = self.store.updates.lock().map_err(|_| io::Error::other("state lock"))?;
        copy_committed(&self.store.layout, generation, bytes)
    }
}

fn copy_committed(layout: &Layout, generation: u64, bytes: &[u8]) -> io::Result<()> {
    write_copy(layout, bytes)?;
    let guard = Guard {
        state: Status::Eligible,
        grant_sha256: Some(digest(bytes)),
        ..Guard::blocked(generation)
    };
    guard.save(layout)
}

fn write_copy(layout: &Layout, bytes: &[u8]) -> io::Result<()> {
    let key = key(layout).ok_or(io::ErrorKind::NotFound)?;
    let path = layout.current().join(key);
    store_io::check_parents(&layout.private, &path)?;
    store_io::write_atomic(&path, bytes, 0o600)?;
    sync_directories(&path, &layout.last_good())
}

fn save_ready(store: &Store, bytes: &[u8]) -> io::Result<bool> {
    let _updates = store.updates.lock().map_err(|_| io::Error::other("state lock"))?;
    let layout = &store.layout;
    let key = key(layout).ok_or(io::ErrorKind::NotFound)?;
    let path = layout.current().join(key);
    let record = GrantRecord::read(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if !record.linked
        || !layout.portos.as_ref().is_some_and(|binding| binding.matches(&record))
        || read_backup(layout, &path)?.as_deref() == Some(bytes)
    {
        return Ok(false);
    }
    // Ready can copy an admitted grant but cannot make an untracked or fenced
    // copy eligible. Only the owner's pairing and rotation commits do that.
    write_copy(layout, bytes)?;
    Ok(true)
}

impl GrantBackup for Backup {
    fn fence(&self, generation: u64) -> Result<(), AuthError> {
        let layout = &self.store.layout;
        let _updates = self.store.updates.lock().map_err(|_| AuthError::Storage)?;
        if Guard::read(layout).is_some_and(|guard| guard.state == Status::Attempted && guard.generation == generation) {
            return Ok(());
        }
        Guard::blocked(generation).save(layout).map_err(|_| AuthError::Storage)
    }

    fn committed(&self, generation: u64, record: &Secret<Vec<u8>>, pairing: bool) {
        let trigger = if pairing { "portos_pairing" } else { "portos_rotation" };
        let (event, fields) = if self.copy(generation, record.expose()).is_ok() {
            (
                "state.saved",
                json!({"trigger": trigger, "items": [Item::PortosGrant.name()]}),
            )
        } else {
            ("state.save_failed", json!({"trigger": trigger, "reason": "io"}))
        };
        emit(self.store, Some(&mut self.trace.clone()), event, fields);
    }

    fn ready(&self, record: &Secret<Vec<u8>>) {
        let (event, fields) = match save_ready(self.store, record.expose()) {
            Ok(false) => return,
            Ok(true) => (
                "state.saved",
                json!({"trigger": "ready", "items": [Item::PortosGrant.name()]}),
            ),
            Err(_) => ("state.save_failed", json!({"trigger": "ready", "reason": "io"})),
        };
        emit(self.store, Some(&mut self.trace.clone()), event, fields);
    }
}

#[cfg(test)]
mod tests;
