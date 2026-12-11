//! Timer entries and persistence. The owner supplies the wall clock at each operation.
mod entry;
mod store;

pub use echo_core_api::WakeId;
pub use entry::{Arm, ArmedBy, Due, Entry, Kind, Scope, WatchSpec};
pub use store::{FileStore, Store, StoreError};

use entry::Armed;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

#[derive(Clone, Copy)]
pub struct Limits {
    pub max_durable: u32,
    pub max_session: u32,
    pub min_period: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_durable: 32,
            max_session: 8,
            min_period: Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CronError {
    TooMany,
    PeriodTooShort,
    InPast,
    Unavailable,
    Store,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Snapshot {
    next_id: u64,
    entries: BTreeMap<String, Armed>,
}

pub struct Cron<S> {
    store: S,
    limits: Limits,
    snapshot: Snapshot,
}

impl<S: Store> Cron<S> {
    /// # Errors
    /// The published store is unreadable or invalid. No new writes are admitted in that case.
    pub fn load(store: S, limits: Limits) -> Result<Self, CronError> {
        let bytes = store.read().map_err(|_| CronError::Store)?;
        let snapshot = bytes
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| CronError::Store))
            .transpose()?
            .unwrap_or_default();
        Ok(Self {
            store,
            limits,
            snapshot,
        })
    }

    /// # Errors
    /// The scope is full, the deadline or period is invalid, or the store rejected the write.
    pub fn arm(&mut self, entry: Entry, now: Timestamp) -> Result<WakeId, CronError> {
        self.arm_with(
            entry,
            now,
            Arm {
                at: now,
                by: ArmedBy::Runner,
                speak: true,
            },
        )
    }

    /// # Errors
    /// The scope is full, the deadline or period is invalid, or the store rejected the write.
    pub fn arm_with(&mut self, entry: Entry, now: Timestamp, arm: Arm) -> Result<WakeId, CronError> {
        let next = entry.kind.next_after(now, self.limits.min_period)?;
        let scope = entry.scope;
        let limit = match scope {
            Scope::Durable => self.limits.max_durable,
            Scope::Session => self.limits.max_session,
        };
        if self
            .snapshot
            .entries
            .values()
            .filter(|armed| armed.entry.scope == scope)
            .count()
            >= limit as usize
        {
            return Err(CronError::TooMany);
        }
        let mut snapshot = self.snapshot.clone();
        snapshot.next_id = snapshot.next_id.checked_add(1).ok_or(CronError::Store)?;
        let id = format!("w_{}", snapshot.next_id);
        snapshot.entries.insert(id.clone(), Armed { entry, arm, next });
        self.commit(snapshot, scope == Scope::Durable)?;
        Ok(WakeId(id))
    }

    pub fn cancel_session(&mut self) -> u32 {
        let before = self.snapshot.entries.len();
        self.snapshot
            .entries
            .retain(|_, armed| armed.entry.scope == Scope::Durable);
        u32::try_from(before - self.snapshot.entries.len()).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub fn next_due(&self) -> Option<Timestamp> {
        self.snapshot.entries.values().map(|armed| armed.next).min()
    }

    /// Settle due entries before releasing their prompts to the caller.
    ///
    /// # Errors
    /// A failed write preserves the previous deadlines and delivers no wake.
    pub fn take_due(&mut self, now: Timestamp) -> Result<Vec<Due>, CronError> {
        let mut due = Vec::new();
        let mut changed_durable = false;
        if self.next_due().is_none_or(|next| next > now) {
            return Ok(due);
        }
        let mut snapshot = self.snapshot.clone();
        snapshot.entries.retain(|id, armed| {
            if now < armed.next {
                return true;
            }
            changed_durable |= armed.entry.scope == Scope::Durable;
            due.push(Due::from_armed(WakeId(id.clone()), armed));
            armed.advance(now)
        });
        due.sort_by_key(|due| due.at);
        self.commit(snapshot, changed_durable)?;
        Ok(due)
    }

    fn commit(&mut self, snapshot: Snapshot, durable: bool) -> Result<(), CronError> {
        if durable {
            let mut disk = snapshot.clone();
            disk.entries.retain(|_, armed| armed.entry.scope == Scope::Durable);
            let bytes = serde_json::to_vec(&disk).map_err(|_| CronError::Store)?;
            self.store.write(&bytes).map_err(|_| CronError::Store)?;
        }
        self.snapshot = snapshot;
        Ok(())
    }
}
