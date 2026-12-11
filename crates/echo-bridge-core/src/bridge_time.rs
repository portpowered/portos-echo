//! The time the bridge tells the model, kept right when the system clock is not.
//!
//! On the Echo nothing sets the system clock: the device firewall lets only the
//! bridge's group out, so Android's own network time never arrives. The bridge
//! therefore measures the offset itself (echo-bridge's `bridge_time::sntp`), and
//! [`now`] is the system clock moved by the last measurement while the two differ
//! by more than [`THRESHOLD_MS`]. The measured time is carried on the monotonic
//! clock, so once root sets the system clock (`echo-bridge clock sync`) the two
//! agree and the system clock is used again at once.
use std::{
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// A system clock this close to the measured time is used as it is.
const THRESHOLD_MS: i64 = 2000;
/// Network time when it was measured, carried forward on the monotonic clock.
static ANCHOR: Mutex<Option<(i64, Instant)>> = Mutex::new(None);

tokio::task_local! {
    /// Model-facing UTC anchor owned by a guarded, fixed-epoch simulation.
    pub static SIM_TIME: Option<(SystemTime, tokio::time::Instant)>;
}

fn reference_ms() -> Option<i64> {
    let (measured, at) = (*ANCHOR.lock().ok()?)?;
    measured.checked_add(i64::try_from(at.elapsed().as_millis()).ok()?)
}

/// The current time for everything the model is told.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
pub fn now() -> SystemTime {
    if let Ok(Some((epoch, start))) = SIM_TIME.try_with(|anchor| *anchor) {
        return epoch.checked_add(start.elapsed()).unwrap_or(epoch);
    }
    corrected(SystemTime::now(), reference_ms())
}

fn differs(system: SystemTime, reference_ms: i64) -> bool {
    let system_ms = system
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok());
    system_ms.is_none_or(|system_ms| system_ms.abs_diff(reference_ms) > THRESHOLD_MS.unsigned_abs())
}

fn corrected(system: SystemTime, reference_ms: Option<i64>) -> SystemTime {
    match reference_ms.map(|reference| (reference, u64::try_from(reference))) {
        Some((signed, Ok(reference))) if differs(system, signed) => UNIX_EPOCH + Duration::from_millis(reference),
        _ => system,
    }
}

/// Adopt network time measured just now as `unix_ms`: [`now`] follows it from here.
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
pub fn anchor(unix_ms: i64) {
    if let Ok(mut anchor) = ANCHOR.lock() {
        *anchor = Some((unix_ms, Instant::now()));
    }
}

/// Whether [`now`] differs from the system clock.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
pub fn is_corrected() -> bool {
    reference_ms().is_some_and(|reference| differs(SystemTime::now(), reference))
}

#[cfg(test)]
mod time_tests;
