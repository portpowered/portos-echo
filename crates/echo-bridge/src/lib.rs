//! Bridge-owned orchestration. Real provider compatibility remains the M2 gate.
#[cfg(not(feature = "codex-embed"))]
compile_error!("echo-bridge requires its codex-embed feature");

pub use echo_bridge_codex::bridge_codex;
pub use echo_bridge_core::bridge_audio;
pub mod bridge_health;
// The screen server handle the voice and the binary's wiring share.
mod bridge_screen;
use echo_bridge_core::bridge_private;
pub use echo_bridge_host::{bridge_input, bridge_operator, bridge_settings};
pub use echo_bridge_state::{bridge_mcp, bridge_muse};
pub mod bridge_runtime;
pub use echo_bridge_state::bridge_state;
#[path = "bridge_time/bridge_time.rs"]
pub mod bridge_time;
pub use echo_bridge_world::bridge_trace;
#[path = "bridge_voice/bridge_voice.rs"]
pub mod bridge_voice;
#[doc(hidden)]
pub use bridge_world::witness as world_witness;
/// Fixed diagnostics never contain input, credentials, audio or provider bodies.
pub use echo_bridge_core::Error;
#[doc(hidden)]
pub use echo_bridge_core::device_wifi;
use echo_bridge_core::media;
use echo_bridge_endpoint::{bridge_a2ui, bridge_endpoint, bridge_vision};
use echo_bridge_state::bridge_connections;
#[doc(hidden)]
pub use echo_bridge_state::bridge_connections::witness as connections_witness;
#[cfg(test)]
use echo_bridge_wake::bridge_camera;
use echo_bridge_wake::{bridge_cloud, bridge_notes, bridge_speaker, bridge_wake};
use echo_bridge_world::{bridge_presentation, bridge_world, clock_receipt};

#[cfg(test)]
#[cfg(unix)]
mod bridge_private_tests;
#[cfg(test)]
mod bridge_spine;
#[cfg(test)]
mod bridge_tls_peer;
#[cfg(test)]
mod reply_fixture;
