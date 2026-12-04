use tokio::sync::watch;

use std::{
    future::Future,
    pin::Pin,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) type Wait<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub(super) trait Clock: Send + Sync + 'static {
    fn now(&self) -> u64;
    fn wait_until(&self, deadline: u64) -> Wait<'_>;
}

pub(super) struct EpochClock;

impl Clock for EpochClock {
    fn now(&self) -> u64 {
        since_epoch().as_secs()
    }

    fn wait_until(&self, deadline: u64) -> Wait<'_> {
        Box::pin(async move {
            loop {
                let remaining = Duration::from_secs(deadline).saturating_sub(since_epoch());
                if remaining.is_zero() {
                    return;
                }
                tokio::time::sleep(remaining.min(Duration::from_secs(3600))).await;
            }
        })
    }
}

#[allow(clippy::disallowed_methods, reason = "Existing host time")]
fn since_epoch() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

#[cfg(test)]
pub(super) use ControlledClock as ManualClock;

/// Task time that moves only when its owner sets it, for guarded simulations.
/// The link's deadlines and token rotation follow it instead of the host clock.
#[derive(Clone)]
pub struct ControlledClock(watch::Sender<u64>);

impl ControlledClock {
    /// Start at `now`, in Unix seconds.
    #[must_use]
    pub fn new(now: u64) -> Self {
        Self(watch::Sender::new(now))
    }

    /// Start at the host's current Unix second.
    #[must_use]
    pub fn from_host() -> Self {
        Self::new(since_epoch().as_secs())
    }

    /// Move to `now`; waiting deadlines at or before it expire.
    pub fn set(&self, now: u64) {
        self.0.send_replace(now);
    }

    /// The current controlled Unix second.
    #[must_use]
    pub fn seconds(&self) -> u64 {
        *self.0.borrow()
    }
}

impl Clock for ControlledClock {
    fn now(&self) -> u64 {
        self.seconds()
    }

    fn wait_until(&self, deadline: u64) -> Wait<'_> {
        Box::pin(async move {
            let _ = self.0.subscribe().wait_for(|now| *now >= deadline).await;
        })
    }
}
