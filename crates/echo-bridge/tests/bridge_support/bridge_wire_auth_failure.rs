//! T3: bounded waits on the trace of a prebuilt bridge process.
use super::*;
#[path = "bridge_wire_auth_failure/trace_wait.rs"]
pub(super) mod trace_wait;

pub(super) async fn wait_event(path: &Path, event: &str, bridge: &mut Process) {
    trace_wait::observe(path, event, || trace_wait::child_state(bridge.child.try_wait())).await;
}
