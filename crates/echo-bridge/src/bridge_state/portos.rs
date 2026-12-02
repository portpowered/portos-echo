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
        let bytes = read_backup(layout, &guard_path(layout)).ok()??;
        let guard: Self = serde_json::from_slice(&bytes).ok()?;
        let digest_valid = match &guard.grant_sha256 {
            Some(digest) => {
                guard.state != Status::Blocked
                    && digest.len() == 64
                    && digest.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            }
            None => guard.state == Status::Blocked,
        };
        (guard.version == 1 && digest_valid).then_some(guard)
    }

    fn save(&self, layout: &Layout) -> io::Result<()> {
        let path = guard_path(layout);
        store_io::check_parents(&layout.private, &path)?;
        store_io::write_atomic(&path, &serde_json::to_vec(self)?, 0o600)?;
        sync_directories(&path, &layout.private)
    }

    fn matches(&self, bytes: &[u8], generation: Option<u64>) -> bool {
        generation == Some(self.generation) && self.grant_sha256.as_deref() == Some(digest(bytes).as_str())
    }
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

// A later Ready must not associate an unchanged grant copy with a different destination.
pub(super) fn before_config_save(layout: &Layout, previous: &store_io::Set) -> io::Result<()> {
    let Some(guard) = Guard::read(layout) else {
        return Ok(());
    };
    let saved = previous.get("bridge.toml").and_then(|bytes| saved_binding(bytes));
    if guard.state != Status::Eligible || saved == layout.portos {
        return Ok(());
    }
    if let Some((live, key)) = layout.portos.as_ref().zip(key(layout))
        && let Some(bytes) = store_io::read_file(&live.path).ok().flatten()
        && previous.get(&key) == Some(&bytes)
        && guard.matches(&bytes, Some(guard.generation))
    {
        return Ok(());
    }
    Guard::blocked(guard.generation).save(layout)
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
            store_io::adopt(&guard_path(layout), &layout.private)?;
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
                if record
                    .as_ref()
                    .is_some_and(|record| record.linked && record.generation <= generation) =>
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
        let exact = guard.matches(bytes, record.generation);
        match (current_binding(layout).as_ref() == Some(binding), exact) {
            (true, true) => {
                guard.state = Status::Attempted;
                guard.save(layout)?;
                Ok(Boot::Confirm)
            }
            (false, true) => Ok(Boot::Discard),
            (true, false) if record.generation <= Some(guard.generation) => Ok(Boot::Discard),
            _ => Ok(Boot::Ordinary),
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
    let key = key(layout).ok_or(io::ErrorKind::NotFound)?;
    let path = layout.current().join(key);
    store_io::check_parents(&layout.private, &path)?;
    store_io::write_atomic(&path, bytes, 0o600)?;
    sync_directories(&path, &layout.last_good())?;
    let guard = Guard {
        state: Status::Eligible,
        grant_sha256: Some(digest(bytes)),
        ..Guard::blocked(generation)
    };
    guard.save(layout)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

    fn record(generation: Option<u64>, linked: bool) -> Vec<u8> {
        let key = p256::ecdsa::SigningKey::from_slice(&[1; 32]).unwrap();
        let point = key.verifying_key().to_sec1_point(false);
        let encode = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
        let mut value = json!({
            "version": 1, "client_id": "synthetic-client", "issuer": "http://127.0.0.1:1",
            "resource": "http://127.0.0.1:1/mcp", "private_key_jwk": {
                "kty": "EC", "crv": "P-256", "d": encode(&key.to_bytes()),
                "x": encode(point.x().unwrap()), "y": encode(point.y().unwrap())
            },
            "grant": linked.then(|| json!({"access_token":"synthetic-access", "refresh_token":"synthetic-refresh",
                "expires_at_unix": 123, "scope": "endpoint:read"})),
        });
        if let Some(generation) = generation {
            value["grant_generation"] = json!(generation);
        }
        serde_json::to_vec(&value).unwrap()
    }

    fn configured(private: &Path) -> Layout {
        let config = format!(
            "[echo]\nhost='127.0.0.1'\n[live]\nmode='chatgpt'\ncredential_file='{p}/live.json'\n[agent]\n\
             [screen]\npairing_token_file='{p}/screen-pairing.txt'\n[audit]\nlog_dir='{p}/logs'\n\
             [mcp]\nstate_dir='{p}/portos'\nclient_id='synthetic-client'\nscopes=['endpoint:read']\n[[mcp.server]]\n\
             name='portos'\nurl='http://127.0.0.1:1/mcp'\nauth='portos_device_code'\n",
            p = private.display()
        );
        let layout = Layout::new(
            &private.join("bridge.toml"),
            &BridgeConfig::from_toml_str(&config).unwrap(),
        );
        store_io::write_atomic(&layout.current().join("bridge.toml"), config.as_bytes(), 0o600).unwrap();
        layout
    }

    #[test]
    fn portos_grant_policy_uses_tracked_generation_and_exact_bytes() {
        let root = tempfile::tempdir().unwrap();
        let layout = configured(root.path());
        let binding = layout.portos.as_ref().unwrap();
        let current = record(Some(3), true);
        let old = record(Some(2), true);
        let legacy = record(None, true);
        let unlinked = record(Some(3), false);
        copy_committed(&layout, 3, &current).unwrap();
        assert!(matches!(policy(&layout, binding, &old, Some(&current)), Policy::Older));
        assert!(matches!(
            policy(&layout, binding, &old, Some(&unlinked)),
            Policy::Unlinked
        ));
        assert!(matches!(
            policy(&layout, binding, &current, Some(&current)),
            Policy::Current
        ));
        assert!(matches!(
            policy(&layout, binding, &current, Some(&legacy)),
            Policy::Unverified
        ));
        assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
        assert!(matches!(
            policy(&layout, binding, &current, Some(b"{}")),
            Policy::Restore(_)
        ));
        let mut edited = current.clone();
        edited.push(b'\n');
        assert!(matches!(policy(&layout, binding, &edited, None), Policy::Unverified));
    }

    #[test]
    fn portos_grant_policy_failed_backup_and_replaced_set_do_not_rearm_fenced_bytes() {
        let root = tempfile::tempdir().unwrap();
        let layout = configured(root.path());
        let binding = layout.portos.as_ref().unwrap();
        let copy = layout.current().join(key(&layout).unwrap());
        let old = record(Some(2), true);
        copy_committed(&layout, 2, &old).unwrap();
        Guard::blocked(2).save(&layout).unwrap();
        let new = record(Some(3), true);
        store_io::write_atomic(&binding.path, &new, 0o600).unwrap();
        fs::write(
            copy.with_file_name(format!(".grant.json.tmp-{}", std::process::id())),
            b"injected collision",
        )
        .unwrap();
        assert_eq!(
            copy_committed(&layout, 3, &new).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&binding.path).unwrap(), new);
        assert_eq!(fs::read(&copy).unwrap(), old);
        assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
        let replacement = store_io::read_set(&layout.current(), &layout).unwrap();
        store_io::publish(&layout.last_good(), &replacement, std::time::UNIX_EPOCH).unwrap();
        assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
        assert_eq!(Guard::read(&layout).unwrap().generation, 2);
    }

    #[test]
    fn portos_grant_schema_rejects_ambiguous_guards() {
        let root = tempfile::tempdir().unwrap();
        let layout = configured(root.path());
        for (state, sha, valid) in [
            ("eligible", json!("1".repeat(64)), true),
            ("staged", json!("a".repeat(64)), true),
            ("attempted", json!("z".repeat(64)), false),
            ("blocked", json!(null), true),
            ("blocked", json!("a".repeat(64)), false),
            ("eligible", json!(null), false),
            ("unknown", json!(null), false),
        ] {
            let row = json!({"version":1, "generation":u64::MAX, "state":state, "grant_sha256":sha});
            store_io::write_atomic(&guard_path(&layout), &serde_json::to_vec(&row).unwrap(), 0o600).unwrap();
            assert_eq!(Guard::read(&layout).is_some(), valid, "state: {state}");
        }
    }
}
