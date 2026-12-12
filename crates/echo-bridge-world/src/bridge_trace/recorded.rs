//! What the trace must know of the tools and runs it records (ADR 0056): the
//! home tools whose rows keep only structure, and whether the run began with
//! a Port OS start, whose delegation payloads are never kept.
use std::future::Future;

/// The runner's wake tools, in the order the runner offers them.
pub const CRON_NAMES: [&str; 8] = [
    "set_timer",
    "set_schedule",
    "update_wake",
    "list_wakes",
    "cancel_wake",
    "start_loop",
    "stop_loop",
    "watch",
];
/// The runner's upload tool.
pub const UPLOAD_NAME: &str = "upload_file";

tokio::task_local! {
    static REMOTE: ();
}

/// Run `work` as a run that a Port OS start began.
pub fn remote_scope<F: Future>(work: F) -> impl Future<Output = F::Output> {
    REMOTE.scope((), work)
}

/// True inside a run that a Port OS start began.
#[must_use]
pub fn remote() -> bool {
    REMOTE.try_with(|()| ()).is_ok()
}
