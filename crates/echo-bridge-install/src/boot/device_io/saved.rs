//! A journal entry is forgotten only once Android has written the restored state to disk ([`echo_boot::saved`]):
//! a reboot before that brings the takeover's state back with no entry left to undo it.

use std::{collections::BTreeMap, fs::File, io::Read, path::Path, time::Duration};

use echo_boot::{
    Result,
    alexa::{Journal, PackageState},
    apps::ComponentState,
    saved::{self, PackageRestrictions, SavedSettings},
};

use super::DeviceIo;

/// Android 7.1 writes package state about 10 s after a change, settings within about 2 s.
const POLL: Duration = Duration::from_millis(500);
const POLLS: u32 = 30;
// `package-restrictions.xml` names every installed package; an Echo Show 5's is about 30 KiB.
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
const UNSAVED: &str = "Android has not saved restored state";

/// A journal entry whose state `pm` or `settings` restored and verified in memory, or one the takeover found
/// unchanged after a failed change.
pub(super) enum Restored {
    Package(String, PackageState),
    Component(String, PackageState),
    /// A component still in its journaled state right after `pm disable`. `pm` may have been killed after Android
    /// took the change, so it is forgotten only while memory and disk both still show the journaled state.
    Unchanged(String, PackageState),
    Setting {
        namespace: String,
        key: String,
        previous: Option<String>,
    },
}

impl Restored {
    fn file(&self) -> Option<&'static str> {
        match self {
            Self::Package(..) | Self::Component(..) | Self::Unchanged(..) => Some(saved::PACKAGE_RESTRICTIONS),
            Self::Setting { namespace, .. } => saved::settings_file(namespace),
        }
    }

    /// Whether `xml`, the saved file, holds the restored state.
    fn saved_in(&self, xml: &str) -> bool {
        match self {
            Self::Package(name, previous) => {
                let wanted = match previous {
                    PackageState::Default => 0,
                    PackageState::Enabled => 1,
                };
                PackageRestrictions::parse(xml).and_then(|file| file.state(name)) == Some(wanted)
            }
            Self::Component(name, previous) | Self::Unchanged(name, previous) => {
                name.split_once('/').is_some_and(|(package, class)| {
                    PackageRestrictions::parse(xml)
                        .is_some_and(|file| file.component(package, class) == component_state(*previous))
                })
            }
            Self::Setting { key, previous, .. } => {
                SavedSettings::parse(xml).is_some_and(|file| file.holds(key, previous.as_deref()))
            }
        }
    }

    /// Drops the journal entry this restored, if the journal still records it; whether it did.
    fn forget(&self, journal: &mut Journal) -> bool {
        match self {
            Self::Package(name, previous) => remove(&mut journal.packages, name, *previous),
            Self::Component(name, previous) | Self::Unchanged(name, previous) => {
                remove(&mut journal.components, name, *previous)
            }
            Self::Setting {
                namespace,
                key,
                previous,
            } => {
                let before = journal.settings.len();
                journal
                    .settings
                    .retain(|entry| (&entry.namespace, &entry.key, &entry.previous) != (namespace, key, previous));
                journal.settings.len() != before
            }
        }
    }
}

impl DeviceIo {
    /// Reads the saved state until it holds every entry of `pending`, pausing [`POLL`] at most [`POLLS`] times,
    /// then forgets those it holds. True if it held them all; an entry it does not hold is kept, so the next
    /// takeover or restore does it again.
    pub(super) fn forget_saved(&self, mut pending: Vec<Restored>, log: &mut impl FnMut(&'static str)) -> Result<bool> {
        let mut saved = Vec::new();
        for poll in 0..=POLLS {
            if pending.is_empty() {
                break;
            }
            if poll > 0 {
                (self.pause)(POLL);
            }
            saved.extend(self.take_saved(&mut pending));
        }
        if !pending.is_empty() {
            log(UNSAVED);
        }
        self.forget(&saved)?;
        Ok(pending.is_empty())
    }

    /// Forgets now, without waiting, whatever of `pending` the saved state already holds, and keeps the rest.
    pub(super) fn forget_saved_now(&self, pending: &mut Vec<Restored>) -> Result<()> {
        let saved = self.take_saved(pending);
        self.forget(&saved)
    }

    /// Moves out of `pending` the entries the saved state holds, reading each saved file once. An unchanged
    /// component that memory now shows changed leaves `pending` without being forgotten: `pm` took after all, and
    /// its entry stays for restore.
    fn take_saved(&self, pending: &mut Vec<Restored>) -> Vec<Restored> {
        let mut files = BTreeMap::new();
        let mut saved = Vec::new();
        for entry in std::mem::take(pending) {
            match self.unchanged_in_memory(&entry) {
                Some(true) => (),
                Some(false) => continue,
                None => {
                    pending.push(entry);
                    continue;
                }
            }
            let xml = entry.file().and_then(|name| {
                files
                    .entry(name)
                    .or_insert_with(|| read(&self.saved.join(name)))
                    .as_deref()
            });
            if xml.is_some_and(|xml| entry.saved_in(xml)) {
                saved.push(entry);
            } else {
                pending.push(entry);
            }
        }
        saved
    }

    /// Whether memory still shows an unchanged component's journaled state, or none if it cannot be read. Restored
    /// entries are true: `pm` verified them.
    fn unchanged_in_memory(&self, entry: &Restored) -> Option<bool> {
        let Restored::Unchanged(name, previous) = entry else {
            return Some(true);
        };
        let (package, class) = name.split_once('/')?;
        let state = self.component(package, class).ok()?;
        Some(state.is_none_or(|state| state == component_state(*previous)))
    }

    fn forget(&self, saved: &[Restored]) -> Result<()> {
        if saved.is_empty() {
            return Ok(());
        }
        let mut journal = self.load()?.unwrap_or_default();
        if saved
            .iter()
            .fold(false, |changed, entry| entry.forget(&mut journal) | changed)
        {
            self.save(&journal)?;
        }
        Ok(())
    }
}

fn component_state(previous: PackageState) -> ComponentState {
    match previous {
        PackageState::Default => ComponentState::Default,
        PackageState::Enabled => ComponentState::Enabled,
    }
}

/// Removes `name` from `entries` if it still maps to `previous`; whether it did.
fn remove(entries: &mut BTreeMap<String, PackageState>, name: &str, previous: PackageState) -> bool {
    entries.get(name) == Some(&previous) && entries.remove(name).is_some()
}

/// A saved state file, or none while it is missing, unreadable or too large: nothing it holds is confirmed.
fn read(path: &Path) -> Option<String> {
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(FILE_LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= FILE_LIMIT).then_some(text)
}
