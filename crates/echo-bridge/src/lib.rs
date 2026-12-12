//! Bridge-owned orchestration. Real provider compatibility remains the M2 gate.
#[cfg(not(feature = "codex-embed"))]
compile_error!("echo-bridge requires its codex-embed feature");

pub use echo_bridge_codex::bridge_codex;
pub use echo_bridge_core::bridge_audio;
pub use echo_bridge_host::{bridge_input, bridge_operator, bridge_settings};
pub use echo_bridge_state::{bridge_mcp, bridge_muse};
pub use echo_bridge_voice_session::bridge_health;
use echo_bridge_voice_session::bridge_screen;
pub mod bridge_runtime;
pub use echo_bridge_state::bridge_state;
#[path = "bridge_time/bridge_time.rs"]
pub mod bridge_time;
pub use echo_bridge_world::bridge_trace;
#[path = "bridge_voice/voice_owner.rs"]
pub mod bridge_voice;
#[doc(hidden)]
pub use bridge_world::witness as world_witness;
/// Fixed diagnostics never contain input, credentials, audio or provider bodies.
pub use echo_bridge_core::Error;
#[doc(hidden)]
pub use echo_bridge_core::device_wifi;
use echo_bridge_endpoint::bridge_endpoint;
#[cfg(test)]
use echo_bridge_state::bridge_connections;
#[doc(hidden)]
pub use echo_bridge_state::bridge_connections::witness as connections_witness;
#[cfg(test)]
use echo_bridge_wake::{bridge_camera, bridge_notes};
use echo_bridge_wake::{bridge_speaker, bridge_wake};
#[cfg(test)]
use echo_bridge_world::clock_receipt;
use echo_bridge_world::{bridge_presentation, bridge_world};

#[cfg(test)]
#[cfg(unix)]
mod bridge_private_tests;
#[cfg(test)]
mod bridge_spine;
#[cfg(test)]
mod reply_fixture;
