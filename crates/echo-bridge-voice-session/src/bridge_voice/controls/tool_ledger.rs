//! Persist reservations before effects; ambiguity never authorizes replay.
//!
//! A reservation counts once its line and newline are synced, and its effect
//! runs only after that, so a torn tail (a crash mid-write, or the zero-filled
//! blocks a crash can leave) never reserved anything: open truncates it. An
//! undecodable whole line is skipped and counted, never a refusal to open: one
//! bad line must not keep voice from starting.
use crate::{Error, bridge_trace::Trace};
use echo_agent_api::ToolError;
use serde_json::json;
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const NAME: &str = "codex-tool-ledger.jsonl";
const COMPACTING: &str = "codex-tool-ledger.jsonl.compact";
/// A ledger of more lines is compacted on open to its newest `KEEP` keys. A
/// key names one call of one Codex thread and turn; only a call of a recent
/// turn can be asked again, so old keys guard nothing.
const LIMIT: usize = 2048;
const KEEP: usize = 512;

/// What opening the ledger repaired, for its trace row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Opened {
    torn_bytes: usize,
    skipped: usize,
    compacted: usize,
}

impl Opened {
    /// Record a repair; an intact ledger writes no row.
    /// # Errors
    /// The trace refused the row.
    pub fn record(self, trace: &mut Trace) -> Result<(), Error> {
        if self == Self::default() {
            return Ok(());
        }
        trace.record(
            "tool_ledger.repaired",
            None,
            json!({"torn_bytes": self.torn_bytes, "skipped": self.skipped, "compacted": self.compacted}),
        )
    }
}

pub(super) struct Ledger {
    file: File,
    keys: HashSet<String>,
    failed: bool,
    opened: Opened,
}

impl Ledger {
    pub fn open(directory: &Path) -> Result<Self, ToolError> {
        crate::bridge_private::directory(directory).map_err(|_| ToolError::Transport)?;
        let path = directory.join(NAME);
        let mut file = lock(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|_| ToolError::Transport)?;
        let whole = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        let mut opened = Opened {
            torn_bytes: bytes.len() - whole,
            ..Opened::default()
        };
        if opened.torn_bytes > 0 {
            let length = u64::try_from(whole).map_err(|_| ToolError::Transport)?;
            file.set_len(length)
                .and_then(|()| file.sync_data())
                .map_err(|_| ToolError::Transport)?;
        }
        let (mut keys, mut seen, skipped) = decode(&bytes[..whole]);
        opened.skipped = skipped;
        if keys.len() > LIMIT {
            let kept = keys.split_off(keys.len() - KEEP);
            if let Some(compacted) = compact(directory, &path, &kept)? {
                file = compacted;
                opened.compacted = keys.len();
                seen = kept.into_iter().collect();
            }
        }
        Ok(Self {
            file,
            keys: seen,
            failed: false,
            opened,
        })
    }

    #[must_use]
    pub fn opened(&self) -> Opened {
        self.opened
    }

    pub fn reserve(&mut self, key: &str) -> Result<(), ToolError> {
        if self.failed {
            return Err(ToolError::Transport);
        }
        if key.is_empty() || !self.keys.insert(key.into()) {
            return Err(ToolError::Denied);
        }
        let mut bytes = serde_json::to_vec(key).map_err(|_| ToolError::Transport)?;
        bytes.push(b'\n');
        // Mark failed before writing: partial output is never recoverable here.
        self.failed = true;
        self.file
            .write_all(&bytes)
            .and_then(|()| self.file.sync_data())
            .map_err(|_| ToolError::Transport)?;
        self.failed = false;
        Ok(())
    }
}

impl Drop for Ledger {
    fn drop(&mut self) {
        // Release the owning description even during another thread's pre-exec fork.
        let _ = self.file.unlock();
    }
}

/// The keys in file order, the set of them, and how many lines were skipped:
/// undecodable, empty or repeated (a repeated key stays reserved).
fn decode(bytes: &[u8]) -> (Vec<String>, HashSet<String>, usize) {
    let (mut keys, mut seen, mut skipped) = (Vec::new(), HashSet::new(), 0);
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        match serde_json::from_slice::<String>(line) {
            Ok(key) if !key.is_empty() && seen.insert(key.clone()) => keys.push(key),
            _ => skipped += 1,
        }
    }
    (keys, seen, skipped)
}

fn lock(path: &Path) -> Result<File, ToolError> {
    if path.symlink_metadata().is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(ToolError::Transport);
    }
    let mut options = OpenOptions::new();
    let file = crate::bridge_private::file(options.create(true).read(true).append(true))
        .open(path)
        .map_err(|_| ToolError::Transport)?;
    file.try_lock().map_err(|_| ToolError::Transport)?;
    Ok(file)
}

/// Write the kept keys to a fresh file and rename it over the ledger: a crash
/// leaves either the old ledger or the whole new one. A compaction that fails
/// before the rename keeps the old ledger (none). The old file stays locked
/// until the new one is, so a second opener fails closed.
fn compact(directory: &Path, path: &Path, keys: &[String]) -> Result<Option<File>, ToolError> {
    let fresh = directory.join(COMPACTING);
    if write_fresh(&fresh, keys)
        .and_then(|()| fs::rename(&fresh, path))
        .is_err()
    {
        let _ = fs::remove_file(&fresh);
        return Ok(None);
    }
    lock(path).map(Some)
}

fn write_fresh(fresh: &Path, keys: &[String]) -> std::io::Result<()> {
    if fresh.symlink_metadata().is_ok() {
        fs::remove_file(fresh)?;
    }
    let mut bytes = Vec::new();
    for key in keys {
        serde_json::to_writer(&mut bytes, key)?;
        bytes.push(b'\n');
    }
    let mut options = OpenOptions::new();
    let mut file = crate::bridge_private::file(options.create_new(true).write(true)).open(fresh)?;
    file.write_all(&bytes)?;
    file.sync_data()
}

#[cfg(test)]
#[path = "tool_ledger_tests.rs"]
mod tests;
