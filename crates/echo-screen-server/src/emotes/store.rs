//! The agent's saved emotes on disk: `<home>/emotes/<name>/<version>.json`.
//! Writes are a temporary file and a rename, so a restart never sees half a
//! file. A file that fails validation at load is skipped and reported.
use super::{builtin, format::Emote, format::Refusal, format::valid_name};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};
use tokio::sync::watch;

/// The most saved emotes; the built-ins do not count.
pub const MAX_EMOTES: usize = 64;
/// The versions each saved emote keeps.
pub const KEPT_VERSIONS: usize = 10;

/// The emote library: the built-ins and what the agent saved. Clones share it.
#[derive(Clone)]
pub struct EmoteLibrary {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    saved: Mutex<BTreeMap<String, Saved>>,
    /// Held for a whole save or removal, so writes never interleave.
    writer: Mutex<()>,
    /// The saved names, for the art that draws them.
    names: Arc<watch::Sender<BTreeSet<String>>>,
}

/// One saved emote: its valid versions, ascending, and the current one.
struct Saved {
    versions: Vec<u32>,
    current: Emote,
}

/// One current emote, as `list_emotes` and `/emotes/v1` show it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub name: String,
    pub description: String,
    /// The current version; 0 is the built-in itself.
    pub version: u32,
    pub builtin: bool,
    /// A saved version replaces the built-in.
    pub overridden: bool,
}

/// One definition of an emote and the versions it has.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub emote: Emote,
    pub version: u32,
    /// Every version `get` can read, ascending; 0 is the built-in.
    pub versions: Vec<u32>,
}

/// A save's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub name: String,
    pub version: u32,
    /// No saved version of this name existed before.
    pub created: bool,
    pub keyframes: usize,
}

/// Why a library operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryError {
    /// The definition breaks a rule of the format.
    Invalid(Refusal),
    /// A new name would pass [`MAX_EMOTES`].
    Full,
    /// No emote, or no such version, has this name.
    Unknown,
    /// A built-in has no saved version to remove.
    Builtin,
    /// The disk refused.
    Storage,
}

/// A file skipped at load. `name` is none when the directory is no emote name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub name: Option<String>,
    pub version: Option<u32>,
    pub field: String,
    pub reason: &'static str,
}

impl EmoteLibrary {
    /// Load the library under `root`, skipping (and reporting) invalid files.
    /// A missing directory is an empty library.
    #[must_use]
    pub fn open(root: &Path) -> (Self, Vec<Skipped>) {
        Self::open_with(root, Arc::new(watch::channel(BTreeSet::new()).0))
    }

    pub(crate) fn open_with(root: &Path, names: Arc<watch::Sender<BTreeSet<String>>>) -> (Self, Vec<Skipped>) {
        let (saved, skipped) = load(root);
        names.send_replace(saved.keys().cloned().collect());
        let inner = Inner {
            root: root.to_owned(),
            saved: Mutex::new(saved),
            writer: Mutex::new(()),
            names,
        };
        (Self { inner: Arc::new(inner) }, skipped)
    }

    pub(crate) fn names(&self) -> Arc<watch::Sender<BTreeSet<String>>> {
        self.inner.names.clone()
    }

    /// Whether a built-in or a saved emote has this name.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        builtin::named(name).is_some() || self.inner.names.borrow().contains(name)
    }

    /// Every current emote: the built-ins in their order, then the saved ones by name.
    #[must_use]
    pub fn list(&self) -> Vec<Summary> {
        let saved = self.inner.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let builtins = builtin::all().iter().map(|emote| match saved.get(emote.name()) {
            Some(entry) => summary(&entry.current, entry.versions.last(), true),
            None => summary(emote, None, true),
        });
        let own = saved
            .iter()
            .filter(|(name, _)| builtin::named(name).is_none())
            .map(|(_, entry)| summary(&entry.current, entry.versions.last(), false));
        builtins.chain(own).collect()
    }

    /// The current definition of `name`, or one of its versions.
    ///
    /// # Errors
    /// `Unknown` for an unknown name or version; `Storage` when the file is gone.
    pub async fn get(&self, name: &str, version: Option<u32>) -> Result<Found, LibraryError> {
        let library = self.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || library.get_blocking(&name, version))
            .await
            .map_err(|_| LibraryError::Storage)?
    }

    /// The current definition and version of `name`, from memory.
    pub(crate) fn current(&self, name: &str) -> Option<(Emote, u32)> {
        let saved = self.inner.saved.lock().unwrap_or_else(PoisonError::into_inner);
        match saved.get(name) {
            Some(entry) => Some((entry.current.clone(), entry.versions.last().copied().unwrap_or(0))),
            None => builtin::named(name).map(|emote| (emote.clone(), 0)),
        }
    }

    /// Validate `value` and write it as its name's next version.
    ///
    /// # Errors
    /// `Invalid` with the refused field, `Full`, or `Storage`.
    pub async fn save(&self, value: Value) -> Result<Written, LibraryError> {
        let library = self.clone();
        tokio::task::spawn_blocking(move || library.save_blocking(&value))
            .await
            .map_err(|_| LibraryError::Storage)?
    }

    /// Remove every saved version of `name`; a built-in comes back.
    /// Returns whether a built-in was restored.
    ///
    /// # Errors
    /// `Unknown`, `Builtin` for a built-in with nothing saved, or `Storage`.
    pub async fn remove(&self, name: &str) -> Result<bool, LibraryError> {
        let library = self.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || library.remove_blocking(&name))
            .await
            .map_err(|_| LibraryError::Storage)?
    }

    fn get_blocking(&self, name: &str, version: Option<u32>) -> Result<Found, LibraryError> {
        let builtin = builtin::named(name);
        let (versions, current) = {
            let saved = self.inner.saved.lock().unwrap_or_else(PoisonError::into_inner);
            let entry = saved.get(name);
            let mut versions: Vec<u32> = builtin.map(|_| 0).into_iter().collect();
            versions.extend(entry.iter().flat_map(|entry| entry.versions.iter().copied()));
            (versions, entry.map(|entry| entry.current.clone()))
        };
        let latest = *versions.last().ok_or(LibraryError::Unknown)?;
        let version = version.unwrap_or(latest);
        let emote = match (version, current, builtin) {
            (0, _, Some(builtin)) => builtin.clone(),
            (_, Some(current), _) if version == latest => current,
            (_, Some(_), _) if versions.contains(&version) => {
                read(&self.inner.root.join(name).join(format!("{version}.json")), name)
                    .map_err(|_| LibraryError::Storage)?
            }
            _ => return Err(LibraryError::Unknown),
        };
        Ok(Found {
            emote,
            version,
            versions,
        })
    }

    fn save_blocking(&self, value: &Value) -> Result<Written, LibraryError> {
        let emote = Emote::parse(value).map_err(LibraryError::Invalid)?;
        let name = emote.name().to_owned();
        // One writer at a time; readers wait only for the index update.
        let _writer = self.inner.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let (created, count) = {
            let saved = self.inner.saved.lock().unwrap_or_else(PoisonError::into_inner);
            (!saved.contains_key(&name), saved.len())
        };
        if created && count >= MAX_EMOTES {
            return Err(LibraryError::Full);
        }
        let directory = self.inner.root.join(&name);
        std::fs::create_dir_all(&directory).map_err(|_| LibraryError::Storage)?;
        let on_disk = numbered(&directory);
        let version = on_disk.last().map_or(Some(1), |last| last.checked_add(1));
        let version = version.ok_or(LibraryError::Storage)?;
        write(&directory.join(format!("{version}.json")), &emote).map_err(|_| LibraryError::Storage)?;
        // Keep the newest versions only, valid or not.
        let mut kept: Vec<u32> = on_disk.into_iter().chain([version]).collect();
        let excess = kept.len().saturating_sub(KEPT_VERSIONS);
        for old in kept.drain(..excess) {
            let _ = std::fs::remove_file(directory.join(format!("{old}.json")));
        }
        let keyframes = emote.keyframes();
        let mut saved = self.inner.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = saved.entry(name.clone()).or_insert_with(|| Saved {
            versions: Vec::new(),
            current: emote.clone(),
        });
        entry.versions.retain(|held| kept.contains(held));
        entry.versions.push(version);
        entry.current = emote;
        drop(saved);
        self.inner.names.send_if_modified(|names| names.insert(name.clone()));
        Ok(Written {
            name,
            version,
            created,
            keyframes,
        })
    }

    fn remove_blocking(&self, name: &str) -> Result<bool, LibraryError> {
        let _writer = self.inner.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let builtin = builtin::named(name).is_some();
        if !self.inner.names.borrow().contains(name) {
            return Err(if builtin {
                LibraryError::Builtin
            } else {
                LibraryError::Unknown
            });
        }
        // A rename takes every version out of view at once; dropping the
        // temporary directory then reclaims them.
        let trash = tempfile::Builder::new()
            .prefix(".removed-")
            .tempdir_in(&self.inner.root)
            .map_err(|_| LibraryError::Storage)?;
        std::fs::rename(self.inner.root.join(name), trash.path().join(name)).map_err(|_| LibraryError::Storage)?;
        self.inner
            .saved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
        self.inner.names.send_if_modified(|names| names.remove(name));
        Ok(builtin)
    }
}

fn summary(emote: &Emote, version: Option<&u32>, builtin: bool) -> Summary {
    Summary {
        name: emote.name().to_owned(),
        description: emote.description().to_owned(),
        version: version.copied().unwrap_or(0),
        builtin,
        overridden: builtin && version.is_some(),
    }
}

/// The version numbers of the files in `directory`, ascending.
fn numbered(directory: &Path) -> Vec<u32> {
    let mut versions: Vec<u32> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let digits = name.strip_suffix(".json")?;
            (!digits.starts_with('0')).then(|| digits.parse().ok()).flatten()
        })
        .collect();
    versions.sort_unstable();
    versions
}

fn load(root: &Path) -> (BTreeMap<String, Saved>, Vec<Skipped>) {
    let mut saved = BTreeMap::new();
    let mut skipped = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return (saved, skipped);
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            // A removal the bridge did not finish reclaiming.
            let _ = std::fs::remove_dir_all(entry.path());
            continue;
        }
        if !valid_name(&name) || saved.len() >= MAX_EMOTES {
            let reason = if valid_name(&name) { "too_many" } else { "bad_name" };
            let name = valid_name(&name).then_some(name);
            skipped.push(Skipped {
                name,
                version: None,
                field: "name".into(),
                reason,
            });
            continue;
        }
        let mut versions = Vec::new();
        let mut current = None;
        for version in numbered(&entry.path()) {
            match read(&entry.path().join(format!("{version}.json")), &name) {
                Ok(emote) => {
                    versions.push(version);
                    current = Some(emote);
                }
                Err(refusal) => skipped.push(Skipped {
                    name: Some(name.clone()),
                    version: Some(version),
                    field: refusal.field,
                    reason: refusal.reason,
                }),
            }
        }
        if let Some(current) = current {
            saved.insert(name, Saved { versions, current });
        }
    }
    (saved, skipped)
}

/// One version file: at most 16 KiB, valid, and of the directory's name.
fn read(path: &Path, name: &str) -> Result<Emote, Refusal> {
    let unreadable = || Refusal {
        field: "emote".into(),
        reason: "unreadable",
    };
    let file = std::fs::File::open(path).map_err(|_| unreadable())?;
    let mut bytes = Vec::new();
    file.take(super::format::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() > super::format::MAX_BYTES {
        return Err(Refusal {
            field: "emote".into(),
            reason: "too_large",
        });
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    let emote = Emote::parse(&value)?;
    if emote.name() != name {
        return Err(Refusal {
            field: "name".into(),
            reason: "mismatch",
        });
    }
    Ok(emote)
}

/// Write `emote` to `path` through a temporary file and a rename.
fn write(path: &Path, emote: &Emote) -> std::io::Result<()> {
    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(&serde_json::to_vec(emote).map_err(std::io::Error::other)?)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
