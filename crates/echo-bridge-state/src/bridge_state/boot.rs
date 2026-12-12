//! Start from last-good copies when the live config or settings overlay is broken.
//!
//! Runs once per bridge process, before the config is parsed. It takes the run
//! lock ([`lock`]), then repairs `bridge.toml` and then the settings overlay from
//! last-good when they fail to load or validate and the copy passes, keeps each
//! broken file as `<name>.rejected-<stamp>`, and installs the store the runtime
//! hooks use ([`Locked::reconcile`]). Between the two the binary prepares
//! embedded Codex's environment from [`Locked::codex`].
use super::{STORE, Store, layout, store_io};
use crate::bridge_trace::Trace;
use echo_config::{BridgeConfig, CodexConfig};
use serde_json::json;
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::Write as _,
    path::{Path, PathBuf},
};

const LAST_GOOD_CONFIG: &str = "last-good/current/bridge.toml";

/// A restored item, for the trace, stderr and the screen warning.
struct Restored {
    item: &'static str,
    file: &'static str,
}

/// A bridge run that holds the run lock and has not repaired anything yet.
pub struct Locked {
    config_path: PathBuf,
    private: PathBuf,
    lock: File,
    codex: Option<CodexConfig>,
}

/// Take this bridge run's lock. Without a `--config` file that loads or has a
/// last-good copy, or while another bridge holds the run lock, it returns `None`:
/// nothing is written and the hooks stay inactive.
#[must_use]
pub fn lock(args: &[String]) -> Option<Locked> {
    let config_path = flag(args, "--config").map(PathBuf::from)?;
    let private = layout::private_dir(&config_path);
    // A missing or broken config without a copy is the caller's start-up error:
    // nothing, not even the run lock, is created beside it.
    if !config_path.is_file() {
        return None;
    }
    let base = BridgeConfig::load(&config_path);
    let last_good = private.join(LAST_GOOD_CONFIG);
    if base.is_err() && !last_good.is_file() {
        return None;
    }
    let lock = run_lock(&private)?;
    let codex = base
        .or_else(|_| BridgeConfig::load(last_good))
        .ok()
        .map(|base| base.codex);
    Some(Locked {
        config_path,
        private,
        lock,
        codex,
    })
}

impl Locked {
    /// The Codex settings of the config or its last-good copy. The binary chooses
    /// embedded Codex's trust and `CODEX_HOME` from them before any repair write or
    /// diagnostic: a successful exec releases this image's lock and the final image
    /// performs the repair.
    #[must_use]
    pub fn codex(&self) -> Option<&CodexConfig> {
        self.codex.as_ref()
    }

    /// Repair the config and settings overlay from last-good and install the store.
    pub fn reconcile(self, args: &[String]) {
        reconcile(args, &self.config_path, &self.private, self.lock);
    }
}

fn reconcile(args: &[String], config_path: &Path, private: &Path, lock: File) {
    let mut restored = Vec::new();
    let mut failed = Vec::new();
    match repair_config(config_path, private) {
        Ok(true) => restored.push(Restored {
            item: "config",
            file: "bridge.toml",
        }),
        Ok(false) => (),
        Err(reason) => failed.push(("config", reason)),
    }
    let trace = flag(args, "--trace").map(PathBuf::from);
    let Ok(base) = BridgeConfig::load(config_path) else {
        if let Some(path) = &trace {
            record(path, "chatgpt", &restored, &failed);
        }
        return;
    };
    let layout = layout::Layout::new(config_path, &base);
    adopt_legacy_tokens(&base);
    match repair_settings(&layout, &base) {
        Ok(true) => restored.push(Restored {
            item: "settings",
            file: "settings.toml",
        }),
        Ok(false) => (),
        Err(reason) => failed.push(("settings", reason)),
    }
    if let Some(path) = &trace {
        record(path, layout.mode_name(), &restored, &failed);
    }
    let warning = (!restored.is_empty()).then(|| {
        let files: Vec<_> = restored.iter().map(|restored| restored.file).collect();
        format!("{}: started from the last-known-good copy", files.join(", "))
    });
    if let Some(warning) = &warning {
        let _ = writeln!(std::io::stderr(), "echo-bridge: {warning}");
    }
    let _ = STORE.set(Store {
        layout,
        base,
        trace,
        warning,
        attempted: std::sync::Mutex::default(),
        updates: std::sync::Mutex::default(),
        _lock: lock,
    });
}

/// Connection tokens an earlier build left in `~/.codex` move into the
/// configured Codex home before Codex starts. Only on the Echo, where boot sets
/// `HOME` to the install's own home; on a PC `~/.codex` is the operator's own
/// Codex home and its tokens are not the bridge's to take.
fn adopt_legacy_tokens(base: &BridgeConfig) {
    let legacy = cfg!(target_os = "android")
        .then(|| std::env::var_os("HOME"))
        .flatten()
        .map(|home| PathBuf::from(home).join(".codex"));
    let home = base.codex.home.as_deref();
    if let (Some(legacy), Some(home)) = (legacy, home)
        && let Ok(true) = crate::bridge_state::credentials::adopt_legacy(&legacy, home)
    {
        let _ = writeln!(
            std::io::stderr(),
            "echo-bridge: connection tokens moved into codex.home"
        );
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let position = args.iter().position(|arg| arg == name)?;
    args.get(position + 1).map(String::as_str)
}

/// The exclusive run lock for this private directory, `None` when another
/// process holds it or it cannot be opened.
pub(super) fn run_lock(private: &Path) -> Option<File> {
    let file = crate::bridge_private::file(OpenOptions::new().create(true).truncate(false).write(true))
        .open(layout::lock_path(private))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// Whether another process holds the run lock or the Codex home lease.
pub(super) fn held(path: &Path) -> bool {
    File::open(path).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

/// `Ok(true)` when the live config was replaced by its last-good copy. A
/// copy that does not validate is refused and the start-up error stands.
fn repair_config(path: &Path, private: &Path) -> Result<bool, &'static str> {
    if BridgeConfig::load_with_warnings(path).is_ok() {
        return Ok(false);
    }
    let copy = private.join(LAST_GOOD_CONFIG);
    let Some(bytes) = store_io::read_file(&copy).ok().flatten() else {
        return Ok(false);
    };
    if BridgeConfig::load(&copy).is_err() {
        return Err("invalid_copy");
    }
    replace(path, &bytes).map(|()| true)
}

fn repair_settings(layout: &layout::Layout, base: &BridgeConfig) -> Result<bool, &'static str> {
    let Some(home) = &base.home else { return Ok(false) };
    let live = home.dir.join("settings.toml");
    if base.check_overlay(&live).is_ok() {
        return Ok(false);
    }
    let copy = layout.current().join("home/settings.toml");
    let Some(bytes) = store_io::read_file(&copy).ok().flatten() else {
        return Ok(false);
    };
    if base.check_overlay(&copy).is_err() {
        return Err("invalid_copy");
    }
    replace(&live, &bytes).map(|()| true)
}

/// Keep the broken file for inspection, then put the copy in its place.
fn replace(live: &Path, copy: &[u8]) -> Result<(), &'static str> {
    let now = crate::bridge_time::now();
    let mode = std::fs::metadata(live).map_or(0o600, |metadata| {
        std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o700
    });
    if let Ok(broken) = std::fs::read(live) {
        store_io::keep_rejected(live, &broken, now).map_err(|_| "write")?;
    }
    store_io::write_atomic(live, copy, mode.max(0o600)).map_err(|_| "write")
}

/// Nothing to report creates no trace: a start-up error leaves no file behind.
fn record(path: &Path, mode: &'static str, restored: &[Restored], failed: &[(&str, &str)]) {
    if restored.is_empty() && failed.is_empty() {
        return;
    }
    let Ok(mut trace) = Trace::open(path, mode) else { return };
    for restored in restored {
        let _ = trace.record("state.restored", None, json!({"item": restored.item}));
    }
    for (item, reason) in failed {
        let _ = trace.record("state.restore_failed", None, json!({"item": item, "reason": reason}));
    }
    let _ = trace.finish();
}
