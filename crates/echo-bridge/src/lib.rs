//! Bridge-owned orchestration. Real provider compatibility remains the M2 gate.
#[cfg(not(feature = "codex-embed"))]
compile_error!("echo-bridge requires its codex-embed feature");

mod bridge_a2ui;
pub use echo_bridge_core::bridge_audio;
mod bridge_camera;
#[path = "bridge_cloud/bridge_cloud.rs"]
mod bridge_cloud;
#[path = "bridge_codex/bridge_codex.rs"]
pub mod bridge_codex;
mod bridge_endpoint;
pub mod bridge_health;
pub mod bridge_input;
pub use echo_bridge_state::{bridge_mcp, bridge_muse};
#[path = "bridge_notes/notes.rs"]
mod bridge_notes;
pub mod bridge_operator;
use echo_bridge_core::bridge_private;
pub mod bridge_runtime;
#[path = "bridge_settings/bridge_settings.rs"]
pub mod bridge_settings;
mod bridge_speaker;
pub use echo_bridge_state::bridge_state;
#[path = "bridge_time/bridge_time.rs"]
pub mod bridge_time;
pub use echo_bridge_world::bridge_trace;
mod bridge_vision;
#[path = "bridge_voice/bridge_voice.rs"]
pub mod bridge_voice;
mod bridge_wake;
#[doc(hidden)]
pub use bridge_world::witness as world_witness;
/// Fixed diagnostics never contain input, credentials, audio or provider bodies.
pub use echo_bridge_core::Error;
#[doc(hidden)]
pub use echo_bridge_core::device_wifi;
use echo_bridge_core::media;
use echo_bridge_state::bridge_connections;
#[doc(hidden)]
pub use echo_bridge_state::bridge_connections::witness as connections_witness;
use echo_bridge_world::{bridge_presentation, bridge_world, clock_receipt};

#[cfg(test)]
#[cfg(unix)]
mod bridge_private_tests;
#[cfg(test)]
mod bridge_spine;
#[cfg(test)]
mod bridge_tls_peer;
