//! Emotes the agent writes (ADR 0054, docs/emotes.md): the format, the
//! library under the bridge home, the page's routes, and which emotes the
//! active pack draws.
mod builtin;
mod format;
pub(crate) mod http;
mod store;
#[cfg(test)]
mod tests;

pub use builtin::NAMES as BUILTIN_NAMES;
pub use format::{Emote, Refusal, rules};
pub use store::{EmoteLibrary, Found, KEPT_VERSIONS, LibraryError, MAX_EMOTES, Skipped, Summary, Written};

use crate::screen_core::Core;
use std::{
    collections::BTreeSet,
    sync::{Arc, OnceLock},
};
use tokio::sync::{Mutex, watch};

/// What the active pack draws: its clip emotes, and whether the page
/// animates a VRM character, which plays every library emote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PackEmotes {
    pub clips: BTreeSet<String>,
    pub vrm: bool,
}

/// The library slot a server fills once it knows the bridge home, and the
/// saved names the art watches from the start.
#[derive(Clone)]
pub(crate) struct Shelf {
    pub library: Arc<OnceLock<EmoteLibrary>>,
    pub names: Arc<watch::Sender<BTreeSet<String>>>,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            library: Arc::default(),
            names: Arc::new(watch::channel(BTreeSet::new()).0),
        }
    }
}

impl Shelf {
    /// Open the library under `root` once; later calls report nothing.
    pub(crate) fn open(&self, root: &std::path::Path) -> Vec<Skipped> {
        if self.library.get().is_some() {
            return Vec::new();
        }
        let (library, skipped) = EmoteLibrary::open_with(root, self.names.clone());
        let _ = self.library.set(library);
        skipped
    }
}

/// The emotes the screen draws, as a page last loaded the active pack: its
/// clips, and under a VRM pack every built-in and saved emote too. Nothing
/// is drawn before a page loads the catalog, or while no pack is active.
#[derive(Clone)]
pub struct EmoteArt {
    pub(crate) core: Arc<Mutex<Core>>,
    pub(crate) shelf: Shelf,
}

impl EmoteArt {
    /// A fixed pack over `library`, for tests without a page.
    #[doc(hidden)]
    #[must_use]
    pub fn fixed(clips: &[&str], vrm: bool, library: Option<EmoteLibrary>) -> Self {
        let core = Core::new(&echo_contracts::secret::Secret::new("fixed-emote-art".into()));
        core.pack_emotes.send_replace(PackEmotes {
            clips: clips.iter().map(|clip| (*clip).to_owned()).collect(),
            vrm,
        });
        let shelf = match library {
            Some(library) => Shelf {
                names: library.names(),
                library: Arc::new(OnceLock::from(library)),
            },
            None => Shelf::default(),
        };
        Self {
            core: Arc::new(Mutex::new(core)),
            shelf,
        }
    }

    async fn pack(&self) -> PackEmotes {
        self.core.lock().await.pack_emotes.borrow().clone()
    }

    /// Whether the screen draws the emote `name` now.
    pub async fn draws(&self, name: &str) -> bool {
        let pack = self.pack().await;
        pack.clips.contains(name) || (pack.vrm && self.in_library(name))
    }

    /// Whether any pack could draw `name`: the active pack's clips, the
    /// built-ins and the saved emotes.
    pub async fn knows(&self, name: &str) -> bool {
        self.pack().await.clips.contains(name) || self.in_library(name)
    }

    /// Whether the active pack is VRM, so library emotes are drawn.
    pub async fn vrm(&self) -> bool {
        self.pack().await.vrm
    }

    /// The active pack's clip emotes, by name.
    pub async fn clips(&self) -> Vec<String> {
        self.pack().await.clips.into_iter().collect()
    }

    /// The library, once the server has opened it under the bridge home.
    #[must_use]
    pub fn library(&self) -> Option<EmoteLibrary> {
        self.shelf.library.get().cloned()
    }

    /// Every current emote; only the built-ins until the library is open.
    #[must_use]
    pub fn summaries(&self) -> Vec<Summary> {
        self.library().map_or_else(builtin_summaries, |library| library.list())
    }

    /// The current definition of `name`, or one of its versions; only the
    /// built-ins (version 0) until the library is open.
    ///
    /// # Errors
    /// As [`EmoteLibrary::get`].
    pub async fn get(&self, name: &str, version: Option<u32>) -> Result<Found, LibraryError> {
        if let Some(library) = self.library() {
            return library.get(name, version).await;
        }
        match (builtin::named(name), version) {
            (Some(emote), None | Some(0)) => Ok(Found {
                emote: emote.clone(),
                version: 0,
                versions: vec![0],
            }),
            _ => Err(LibraryError::Unknown),
        }
    }

    /// How long one pass of the current definition of `name` lasts: a saved
    /// emote, else a built-in; none for a name neither holds.
    #[must_use]
    pub fn length_ms(&self, name: &str) -> Option<u32> {
        match self.library() {
            Some(library) => library.current(name).map(|(emote, _)| emote.duration_ms()),
            None => builtin::named(name).map(Emote::duration_ms),
        }
    }

    fn in_library(&self, name: &str) -> bool {
        builtin::named(name).is_some() || self.shelf.names.borrow().contains(name)
    }

    /// Wakes each time the emotes the screen draws change.
    pub async fn changes(&self) -> EmoteChanges {
        EmoteChanges {
            pack: self.core.lock().await.pack_emotes.subscribe(),
            names: self.shelf.names.subscribe(),
        }
    }
}

/// The built-ins as listed before the library opens: version 0, none overridden.
pub(crate) fn builtin_summaries() -> Vec<Summary> {
    builtin::all()
        .iter()
        .map(|emote| Summary {
            name: emote.name().to_owned(),
            description: emote.description().to_owned(),
            version: 0,
            builtin: true,
            overridden: false,
        })
        .collect()
}

/// Wakes on a change of the active pack's emotes, or of the saved names
/// while that pack is VRM.
pub struct EmoteChanges {
    pack: watch::Receiver<PackEmotes>,
    names: watch::Receiver<BTreeSet<String>>,
}

impl EmoteChanges {
    /// Wait for the next change.
    ///
    /// # Errors
    /// When the server that owns the art is gone.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        loop {
            tokio::select! {
                changed = self.pack.changed() => return changed,
                changed = self.names.changed() => {
                    changed?;
                    if self.pack.borrow().vrm {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Whether a change is waiting, without marking it seen.
    #[must_use]
    pub fn has_changed(&self) -> bool {
        self.pack.has_changed().unwrap_or(false)
            || (self.pack.borrow().vrm && self.names.has_changed().unwrap_or(false))
    }
}
