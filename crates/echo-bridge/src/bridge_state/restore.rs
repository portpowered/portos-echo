//! Put a last-good credential back when admission fails, for one retry.
//!
//! The caller retries admission once and settles the attempt: admitted emits
//! `state.restored{item}`; otherwise the live file gets its original bytes back,
//! `state.restore_failed{item,reason}` is emitted and the relink flow follows.
//! Each last-good copy is tried at most once per process.
use super::{Item, STORE, Store, chatgpt_shaped, emit, granted, store_io};
use crate::bridge_trace::Trace;
use echo_config::LiveMode;
use serde_json::json;
use std::path::PathBuf;

/// A restored live file, with the bytes it held before.
pub(crate) struct Attempt {
    item: Item,
    live: PathBuf,
    original: Option<Vec<u8>>,
}

/// Restore the `ChatGPT` `auth.json` after admission failed with authorization.
/// `ChatGPT` mode only, only over an existing live file that differs from the
/// last-good copy, and only from a copy that does not name an API key.
pub(crate) fn chatgpt_auth() -> Option<Attempt> {
    let store = STORE.get()?;
    if store.layout.mode != LiveMode::Chatgpt {
        return None;
    }
    begin(store, Item::ChatgptAuth, None, None)
}

/// Restore the Port OS grant store when it holds no usable grant.
pub(crate) fn portos_grant(trace: &mut Trace) -> Option<Attempt> {
    begin(STORE.get()?, Item::PortosGrant, Some("grant.json"), Some(trace))
}

fn begin(store: &Store, item: Item, file: Option<&str>, trace: Option<&mut Trace>) -> Option<Attempt> {
    let entry = store.layout.entry(item)?;
    let (key, live) = match file {
        Some(file) => (format!("{}/{file}", entry.key), entry.live.join(file)),
        None => (entry.key.clone(), entry.live.clone()),
    };
    let copy = store_io::read_file(&store.layout.current().join(key)).ok()??;
    let usable = match item {
        Item::ChatgptAuth => chatgpt_shaped(&copy),
        Item::PortosGrant => granted(&copy),
        _ => false,
    };
    let original = store_io::read_file(&live).ok()?;
    if !usable || original.as_deref() == Some(copy.as_slice()) || (item == Item::ChatgptAuth && original.is_none()) {
        return None;
    }
    let tried = (item, store_io::digest(&copy));
    {
        let mut attempted = store.attempted.lock().ok()?;
        if attempted.contains(&tried) {
            return None;
        }
        attempted.push(tried);
    }
    if store_io::write_atomic(&live, &copy, 0o600).is_err() {
        failed(store, trace, item, "write");
        return None;
    }
    Some(Attempt { item, live, original })
}

impl Attempt {
    /// Report the retried admission and put the original back when it failed.
    pub(crate) fn settle(self, admitted: bool, trace: Option<&mut Trace>) {
        let Some(store) = STORE.get() else { return };
        if admitted {
            emit(store, trace, "state.restored", json!({"item": self.item.name()}));
            return;
        }
        let _ = match &self.original {
            Some(bytes) => store_io::write_atomic(&self.live, bytes, 0o600),
            None => std::fs::remove_file(&self.live),
        };
        failed(store, trace, self.item, "not_admitted");
    }
}

fn failed(store: &Store, trace: Option<&mut Trace>, item: Item, reason: &str) {
    emit(
        store,
        trace,
        "state.restore_failed",
        json!({"item": item.name(), "reason": reason}),
    );
}
