//! The core tick (B2).
//!
//! Latency-sensitive work runs on its own event. The core tick covers what has
//! no event of its own: it runs every core subsystem's `on_tick`, in the fixed
//! step order, at the earliest deadline any of them reports, and never more
//! often than once per [`CORE_TICK`].
use std::time::Duration;

/// The core tick's shortest period: 10 Hz.
pub const CORE_TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WakeId(pub String);

pub type WakeIdRef<'a> = &'a WakeId;

pub enum TimersEvent<'a> {
    Due { id: WakeIdRef<'a>, session: bool },
    SessionEnded,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TimersCommand {
    DeliverWake { id: WakeId },
    CancelSession,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimersView {
    /// Core ticks run so far.
    pub ticks: u64,
    /// When the last core tick ran, in World monotonic time.
    pub last: Option<Duration>,
}

impl TimersView {
    /// The earliest time the next core tick may run for a deadline `due`.
    #[must_use]
    pub fn next_tick(&self, due: Duration) -> Duration {
        self.last.map_or(due, |last| due.max(last.saturating_add(CORE_TICK)))
    }
}
