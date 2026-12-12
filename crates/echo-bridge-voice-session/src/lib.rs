//! The voice session (ADR 0056 layer L): the run loop, its controller and capture source, listening,
//! the earcon, the session's tools and policy, the voice view, the screen and the health endpoint.
//! echo-bridge's owner layer (admission, configuration, entry, host, runtime, kill, recovery) drives it.
use echo_bridge_codex::bridge_codex;
#[cfg(test)]
use echo_bridge_core::bridge_audio;
pub mod bridge_health;
// The screen server handle the voice and the binary's wiring share.
pub mod bridge_screen;
use echo_bridge_core::bridge_private;
use echo_bridge_host::{bridge_input, bridge_settings};
use echo_bridge_state::{bridge_connections, bridge_mcp, bridge_muse, bridge_state};
#[path = "bridge_voice/bridge_voice.rs"]
pub mod bridge_voice;
use echo_bridge_core::{Error, device_wifi, media};
use echo_bridge_endpoint::{bridge_a2ui, bridge_endpoint, bridge_vision};
#[cfg(test)]
use echo_bridge_wake::bridge_camera;
use echo_bridge_wake::{bridge_cloud, bridge_notes, bridge_speaker, bridge_wake};
use echo_bridge_world::{bridge_presentation, bridge_trace, bridge_world, clock_receipt};

#[cfg(test)]
mod bridge_tls_peer;
#[cfg(test)]
#[path = "../../echo-bridge/src/reply_fixture.rs"]
mod reply_fixture;
