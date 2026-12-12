//! Layer 2's state half of the echo-bridge binary (ADR 0056): the last-good boot state
//! (`bridge_state`), the device-side connections (`bridge_connections`), the Port OS endpoint
//! grant (`bridge_mcp`) and the in-process Muse link (`bridge_muse`). It depends only on
//! `echo-bridge-core` and `echo-bridge-world` below it, never on `echo-bridge`.
pub mod bridge_connections;
#[path = "bridge_mcp/bridge_mcp.rs"]
pub mod bridge_mcp;
#[path = "bridge_muse/bridge_muse.rs"]
pub mod bridge_muse;
#[path = "bridge_state/mod.rs"]
pub mod bridge_state;
pub mod codex_env;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_private, bridge_time, device_wifi};
use echo_bridge_world::{bridge_trace, bridge_world};
