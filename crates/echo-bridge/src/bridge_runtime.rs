//! Shared voice-owner pieces: the host control boundary, the runtime and the screen.
pub mod bridge_clock;
pub(crate) mod bridge_muse_work;
pub(crate) mod bridge_screen;
pub mod operator;
// The reply pacing's tests with the call's reply audio, which sits above it.
#[cfg(test)]
#[path = "bridge_runtime/bridge_pacing/playout_tests.rs"]
mod pacing_playout_tests;
#[cfg(test)]
#[path = "bridge_runtime/bridge_pacing/reply_lips_tests.rs"]
mod reply_lips_tests;
pub use bridge_screen::VoiceScreen;

use crate::Error;
use serde_json::json;
use std::io::Write;
use tokio::sync::oneshot;

/// Host clock and shutdown boundary. The binary uses real UTC and stdin EOF.
pub struct Control {
    pub utc_day: std::sync::Arc<dyn Fn() -> u64 + Send + Sync>,
    pub shutdown: oneshot::Receiver<bool>,
}

/// Build the threaded runtime used by the voice and operator entry points.
/// # Errors
/// Returns a fixed diagnostic if the runtime cannot start.
pub fn owner_runtime() -> Result<tokio::runtime::Runtime, Error> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.worker_threads(2).enable_all();
    // Embedded Codex startup exceeds Tokio's default worker stack in debug builds.
    builder.thread_stack_size(8 * 1024 * 1024);
    builder.build().map_err(|_| Error::Unavailable)
}

pub(crate) fn publish(event: &str, run: Option<&str>) -> Result<(), Error> {
    let mut value = json!({"event":event});
    if let Some(id) = run {
        value["run_id"] = id.into();
    }
    writeln!(std::io::stdout(), "{value}")
        .and_then(|()| std::io::stdout().flush())
        .map_err(|_| Error::Control)
}
