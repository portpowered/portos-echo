//! Layer 5 of the echo-bridge binary (ADR 0056): the codex call (`bridge_codex`), the bridge's
//! signaling, media and tool session on one initialized app-server generation.
//! It depends only on `echo-bridge-core`, `echo-bridge-world`, `echo-bridge-state`,
//! `echo-bridge-host`, `echo-bridge-wake` and `echo-bridge-endpoint` below it, never on `echo-bridge`.
#[path = "bridge_codex/bridge_codex.rs"]
pub mod bridge_codex;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_audio, media};
use echo_bridge_endpoint::{bridge_a2ui, bridge_endpoint, bridge_vision};
use echo_bridge_host::{bridge_operator, bridge_settings};
use echo_bridge_state::{bridge_connections, bridge_muse, bridge_state};
#[cfg(test)]
use echo_bridge_wake::bridge_notes;
use echo_bridge_wake::{bridge_camera, bridge_wake};
use echo_bridge_world::{bridge_trace, bridge_world, clock_receipt};
