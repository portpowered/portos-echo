//! `echo-bridge state snapshot|restore|list`: operator copies of the boot state
//! for device experiments. Output names sets, times and items, never contents.
use super::{
    boot,
    layout::{self, Layout, chatgpt_shaped},
    portos, store_io,
};
use crate::Error;
use echo_config::BridgeConfig;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const LOCKED: Error = Error::State("state: a bridge holds the run lock");

enum Action {
    Snapshot(String),
    Restore(Option<String>),
    List,
}

pub struct Command {
    config: PathBuf,
    action: Action,
}

/// Parse the words after `state` without reading anything.
/// # Errors
/// Unknown verbs, missing or repeated flags and invalid tags.
pub fn parse(args: &[String]) -> Result<Command, Error> {
    let (verb, flags) = args.split_first().ok_or(Error::Input)?;
    let mut config = None;
    let mut tag = None;
    let mut last_good = false;
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--config" if config.is_none() => config = Some(flags.next().ok_or(Error::Input)?.clone()),
            "--tag" if tag.is_none() && verb != "list" => tag = Some(valid_tag(flags.next())?),
            "--last-good" if !last_good && verb == "restore" => last_good = true,
            _ => return Err(Error::Input),
        }
    }
    let action = match (verb.as_str(), tag, last_good) {
        ("snapshot", Some(tag), false) => Action::Snapshot(tag),
        ("restore", Some(tag), false) => Action::Restore(Some(tag)),
        ("restore", None, true) => Action::Restore(None),
        ("list", None, false) => Action::List,
        _ => return Err(Error::Input),
    };
    Ok(Command {
        config: config.filter(|config| !config.is_empty()).ok_or(Error::Input)?.into(),
        action,
    })
}

fn valid_tag(tag: Option<&String>) -> Result<String, Error> {
    let tag = tag.ok_or(Error::Input)?;
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    if tag.is_empty() || tag.len() > 64 || tag.starts_with('.') || !tag.chars().all(allowed) {
        return Err(Error::Input);
    }
    Ok(tag.clone())
}

impl Command {
    /// # Errors
    /// Refuses a restore while a bridge holds the run lock, an existing tag, a
    /// missing set and any read or write failure, with fixed messages.
    pub fn execute(&self, out: &mut impl Write) -> Result<(), Error> {
        match &self.action {
            Action::Snapshot(tag) => self.snapshot(tag, out),
            Action::Restore(tag) => self.restore(tag.as_deref(), out),
            Action::List => self.list(out),
        }
    }

    fn private(&self) -> PathBuf {
        layout::private_dir(&self.config)
    }

    fn snapshot(&self, tag: &str, out: &mut impl Write) -> Result<(), Error> {
        let private = self.private();
        let layout = layout_from(
            &self.config,
            &[&self.config, &private.join("last-good/current/bridge.toml")],
        )?;
        let snapshots = layout.snapshots();
        let target = snapshots.join(tag);
        if target.exists() {
            return Err(Error::State("state: tag exists"));
        }
        let mut set = store_io::Set::new();
        for entry in &layout.entries {
            set.extend(store_io::read_live(entry).map_err(|_| READ)?.unwrap_or_default());
        }
        let temp = snapshots.join(format!(".tmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        store_io::write_set(&temp, &set).map_err(|_| WRITE)?;
        std::fs::rename(&temp, &target).map_err(|_| WRITE)?;
        store_io::adopt(&snapshots, &private).map_err(|_| WRITE)?;
        let items = names(&layout, &set);
        writeln!(out, "snapshot {tag}: {items}").map_err(|_| Error::Control)
    }

    fn restore(&self, tag: Option<&str>, out: &mut impl Write) -> Result<(), Error> {
        let private = self.private();
        let source = match tag {
            Some(tag) => private.join("snapshots").join(tag),
            None => private.join("last-good/current"),
        };
        if !source.is_dir() {
            return Err(Error::State("state: no such set"));
        }
        let lock = boot::run_lock(&private).ok_or(LOCKED)?;
        store_io::adopt(&layout::lock_path(&private), &private).map_err(|_| WRITE)?;
        let layout = layout_for(&self.config, &source)?;
        if let Some(home) = &layout.codex_home
            && boot::held(&home.join(".echo-codex-owner"))
        {
            return Err(LOCKED);
        }
        let set = store_io::read_set(&source, &layout).map_err(|_| READ)?;
        let mut restored = Vec::new();
        let active = layout_from(
            &self.config,
            &[&self.config, &private.join("last-good/current/bridge.toml")],
        )
        .ok();
        for entry in &layout.entries {
            if entry.item == layout::Item::PortosGrant {
                if let Some(key) = portos::key(&layout)
                    && let Some(bytes) = set.get(&key)
                    && restore_grant(&layout, active.as_ref(), bytes, out)?
                {
                    restored.push(entry.item.name());
                }
                continue;
            }
            let files: Vec<_> = store_io::part(&set, entry).collect();
            // An API-key file is never put back as ChatGPT auth.
            let refused =
                entry.item == layout::Item::ChatgptAuth && files.iter().any(|(_, bytes)| !chatgpt_shaped(bytes));
            if files.is_empty() || refused {
                continue;
            }
            for (name, bytes) in files {
                let path = store_io::live_path(entry, name);
                store_io::write_atomic(&path, bytes, entry.item.live_mode()).map_err(|_| WRITE)?;
                store_io::adopt(&path, &private).map_err(|_| WRITE)?;
            }
            restored.push(entry.item.name());
        }
        drop(lock);
        writeln!(out, "restored: {}", restored.join(" ")).map_err(|_| Error::Control)
    }

    fn list(&self, out: &mut impl Write) -> Result<(), Error> {
        let private = self.private();
        let last_good = private.join("last-good");
        let mut sets = vec![("last-good", "current".to_owned(), last_good.join("current"))];
        for name in store_io::generations(&last_good).map_err(|_| READ)?.into_iter().rev() {
            sets.push(("generation", name.clone(), last_good.join(name)));
        }
        for tag in tags(&private.join("snapshots"))? {
            sets.push(("snapshot", tag.clone(), private.join("snapshots").join(tag)));
        }
        let mut listed = 0;
        for (kind, name, path) in sets {
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            let layout = layout_for(&self.config, &path)?;
            let set = store_io::read_set(&path, &layout).map_err(|_| READ)?;
            let time = metadata.modified().map_or_else(|_| "-".into(), store_io::display_time);
            writeln!(out, "{kind} {name} {time} {}", names(&layout, &set)).map_err(|_| Error::Control)?;
            listed += 1;
        }
        if listed == 0 {
            writeln!(out, "no state sets").map_err(|_| Error::Control)?;
        }
        Ok(())
    }
}

fn restore_grant(layout: &Layout, active: Option<&Layout>, bytes: &[u8], out: &mut impl Write) -> Result<bool, Error> {
    let result = match active {
        Some(active) => portos::restore_offline(layout, active, bytes).map_err(|_| WRITE)?,
        None => portos::Offline::Skipped("freshness unverified"),
    };
    match result {
        portos::Offline::Current => Ok(false),
        portos::Offline::Staged => Ok(true),
        portos::Offline::Skipped(reason) => {
            writeln!(out, "portos_grant: skipped ({reason})").map_err(|_| Error::Control)?;
            Ok(false)
        }
    }
}

const READ: Error = Error::State("state: read failed");
const WRITE: Error = Error::State("state: write failed");

/// Where the items of `set` go: the set's own config when it validates, so a
/// set restores where it was taken; otherwise the live config.
fn layout_for(config: &Path, set: &Path) -> Result<Layout, Error> {
    layout_from(config, &[&set.join("bridge.toml"), config])
}

/// The layout of the first of `candidates` that validates.
fn layout_from(config: &Path, candidates: &[&Path]) -> Result<Layout, Error> {
    candidates
        .iter()
        .find_map(|candidate| BridgeConfig::load(candidate).ok())
        .map(|loaded| Layout::new(config, &loaded))
        .ok_or(Error::State("state: no valid config"))
}

fn tags(snapshots: &Path) -> Result<Vec<String>, Error> {
    let mut tags = Vec::new();
    let Ok(children) = std::fs::read_dir(snapshots) else {
        return Ok(tags);
    };
    for child in children {
        let child = child.map_err(|_| READ)?;
        let name = child.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') && child.file_type().is_ok_and(|kind| kind.is_dir()) {
            tags.push(name);
        }
    }
    tags.sort();
    Ok(tags)
}

fn names(layout: &Layout, set: &store_io::Set) -> String {
    let names: Vec<_> = layout
        .entries
        .iter()
        .filter(|entry| store_io::part(set, entry).next().is_some())
        .map(|entry| entry.item.name())
        .collect();
    if names.is_empty() { "-".into() } else { names.join(",") }
}
