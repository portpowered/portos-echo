//! Last-known-good copies of the bridge's on-disk boot state, and booting from them.
//!
//! After each `bridge.ready`, and again when the app server rewrites the active
//! `ChatGPT` `auth.json` after an admitted account read, the bridge copies its boot
//! state into `<private>/last-good/current`. The private directory is the
//! directory holding the config file. Writes go to a temporary set renamed into
//! place; the old set becomes one of two dated generations. Sets are compared by
//! content digest, so nothing is written while nothing changed.
//!
//! Copies never leave the device: they stay beside the originals, owner-only
//! (directories 0700, files 0600). Traces name items only:
//! `state.saved{trigger,items}`, `state.restored{item}`,
//! `state.restore_failed{item,reason}` and, for a Port OS restore the issuer did
//! not answer, `state.restore_deferred{item,reason}`. Contents, paths and digests are never
//! printed or traced.
//!
//! Every hook here is a no-op unless boot ([`lock`], then [`Locked::reconcile`])
//! installed the store for this process, so in-process runtimes and tests are
//! unaffected.
mod boot;
mod command;
pub mod credentials;
mod layout;
pub mod portos;
mod restore;
pub mod store_io;
#[cfg(test)]
mod tests;

use crate::bridge_trace::Trace;
pub use boot::{Locked, lock};
pub use command::{Command, parse};
use echo_config::{BridgeConfig, LiveMode};
pub use layout::Item;
use layout::{Layout, chatgpt_shaped};
pub use restore::chatgpt_auth;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};
use store_io::Set;

static STORE: OnceLock<Store> = OnceLock::new();

struct Store {
    layout: Layout,
    base: BridgeConfig,
    trace: Option<std::path::PathBuf>,
    warning: Option<String>,
    /// Last-good copies already tried in this process, by item and digest.
    attempted: Mutex<Vec<(Item, [u8; 32])>>,
    updates: Mutex<()>,
    /// The run lock: held for the process lifetime, released on exec or exit.
    _lock: std::fs::File,
}

/// The screen warning a start-up restore left for this process.
pub fn warning() -> Option<String> {
    STORE.get().and_then(|store| store.warning.clone())
}

/// Copy the boot state after a successful `bridge.ready`.
pub fn ready(trace: &mut Trace, grant: Option<&crate::bridge_mcp::Grant>) {
    if let Some(store) = STORE.get() {
        save(store, "ready", None, Some(trace));
        if let Some(grant) = grant {
            grant.save_at_ready();
        }
    }
}

/// Copy the `ChatGPT` credential again after an admitted account read: refresh
/// tokens rotate, so an old copy goes stale. Only once a set exists.
pub fn admitted() {
    if let Some(store) = STORE.get()
        && store.layout.current().is_dir()
    {
        save(store, "admission", Some(Item::ChatgptAuth), None);
    }
}

/// Copy the boot state after a connection was signed in or removed: the
/// saved list, its tokens and the callback front's TLS pair.
pub fn connection(trace: Option<&mut Trace>) {
    if let Some(store) = STORE.get() {
        save(store, "connection", None, trace);
    }
}

/// The private directory beside the config, once the store is open.
pub fn private_dir() -> Option<std::path::PathBuf> {
    STORE.get().map(|store| store.layout.private.clone())
}

/// Drop a credential the owner deliberately removed from every last-good set,
/// so a later restore never brings it back. Operator snapshots are left alone.
pub fn forget(item: Item) {
    if let Some(store) = STORE.get() {
        forget_in(store, item);
    }
}

fn forget_in(store: &Store, item: Item) {
    let Some(entry) = store.layout.entry(item) else { return };
    let Ok(_updates) = store.updates.lock() else { return };
    let last_good = store.layout.last_good();
    let mut sets = store_io::generations(&last_good).unwrap_or_default();
    sets.push("current".into());
    for set in sets {
        let path = last_good.join(set).join(&entry.key);
        let _ = if item.directory() {
            std::fs::remove_dir_all(path)
        } else {
            std::fs::remove_file(path)
        };
    }
}

fn save(store: &Store, trigger: &str, only: Option<Item>, trace: Option<&mut Trace>) {
    let event = match changed_items(store, only) {
        Ok(items) if items.is_empty() => return,
        Ok(items) => ("state.saved", json!({"trigger": trigger, "items": items})),
        Err(_) => ("state.save_failed", json!({"trigger": trigger, "reason": "io"})),
    };
    emit(store, trace, event.0, event.1);
}

fn changed_items(store: &Store, only: Option<Item>) -> std::io::Result<Vec<&'static str>> {
    let _updates = store.updates.lock().map_err(|_| std::io::Error::other("state lock"))?;
    let layout = &store.layout;
    let current = layout.current();
    let previous = store_io::read_set(&current, layout)?;
    let mut next = previous.clone();
    let mut changed = Vec::new();
    for entry in &layout.entries {
        if entry.item == Item::PortosGrant || only.is_some_and(|item| item != entry.item) {
            continue;
        }
        let Some(files) = gather(store, entry) else { continue };
        if store_io::part_digest(&files, entry) == store_io::part_digest(&previous, entry) {
            continue;
        }
        next.retain(|name, _| !store_io::owns(entry, name));
        next.extend(files);
        changed.push(entry.item.name());
    }
    if !changed.is_empty() {
        store_io::publish(&layout.last_good(), &next, crate::bridge_time::now())?;
    }
    Ok(changed)
}

/// The live files of one item when they are usable boot state; `None` keeps the
/// previous copy. Config and settings must validate, the `ChatGPT` credential must
/// be ChatGPT-shaped in `ChatGPT` mode. Port OS has its own commit hook.
fn gather(store: &Store, entry: &layout::Entry) -> Option<Set> {
    let live = &entry.live;
    let files = store_io::read_live(entry).ok()??;
    let bytes = files.get(&entry.key);
    let usable = match entry.item {
        Item::Config => BridgeConfig::load(live).is_ok(),
        Item::Settings => store.base.check_overlay(live).is_ok(),
        Item::ChatgptAuth => store.layout.mode == LiveMode::Chatgpt && bytes.is_some_and(|bytes| chatgpt_shaped(bytes)),
        _ => !files.is_empty(),
    };
    usable.then_some(files)
}

/// Record one state event in the runtime trace, or in the configured trace file
/// before a runtime trace exists. A trace failure never stops the bridge.
fn emit(store: &Store, trace: Option<&mut Trace>, event: &str, fields: Value) {
    match trace {
        Some(trace) => {
            let _ = trace.record(event, None, fields);
        }
        None => {
            if let Some(path) = &store.trace
                && let Ok(mut trace) = Trace::open(path, store.layout.mode_name())
            {
                let _ = trace.record(event, None, fields);
                let _ = trace.finish();
            }
        }
    }
}
