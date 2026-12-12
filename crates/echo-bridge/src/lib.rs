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
#[doc(hidden)]
pub use bridge_world::witness as world_witness;
/// Fixed diagnostics never contain input, credentials, audio or provider bodies.
pub use echo_bridge_core::Error;
#[doc(hidden)]
pub use echo_bridge_core::device_wifi;
use echo_bridge_endpoint::bridge_endpoint;
#[doc(hidden)]
pub use echo_bridge_state::bridge_connections::witness as connections_witness;
pub use echo_bridge_state::bridge_state;
pub use echo_bridge_voice::{bridge_time, bridge_voice};
#[cfg(test)]
use echo_bridge_wake::{bridge_camera, bridge_speaker, bridge_wake};
pub use echo_bridge_world::bridge_trace;
use echo_bridge_world::bridge_world;
#[cfg(test)]
use echo_bridge_world::{bridge_presentation, clock_receipt};

#[cfg(test)]
#[cfg(unix)]
mod bridge_private_tests;
#[cfg(test)]
mod bridge_spine;
#[cfg(test)]
#[path = "bridge_voice/endpoint_tests/endpoint_tests.rs"]
mod endpoint_tests;
#[cfg(test)]
mod reply_fixture;
