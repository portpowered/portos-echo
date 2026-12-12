//! The voice owner (ADR 0056 layer 6, owner half): admission, configuration, entry, host, runtime, kill,
//! recovery and the bridge's clock. It drives the voice session, echo-bridge-voice-session, whose
//! `bridge_voice` its own re-exports whole; echo-bridge's binary wiring runs it.
use echo_bridge_codex::bridge_codex;
#[cfg(test)]
use echo_bridge_core::bridge_audio;
use echo_bridge_core::{Error, device_wifi};
use echo_bridge_endpoint::bridge_endpoint;
use echo_bridge_host::{bridge_input, bridge_operator, bridge_settings};
#[cfg(test)]
use echo_bridge_state::bridge_connections;
use echo_bridge_state::{bridge_mcp, bridge_muse, bridge_state};
use echo_bridge_voice_session::{bridge_health, bridge_screen};
#[cfg(test)]
use echo_bridge_wake::{bridge_camera, bridge_notes};
use echo_bridge_wake::{bridge_speaker, bridge_wake};
#[cfg(test)]
use echo_bridge_world::clock_receipt;
use echo_bridge_world::{bridge_presentation, bridge_trace, bridge_world};
#[path = "bridge_time/bridge_time.rs"]
pub mod bridge_time;
#[path = "bridge_voice/voice_owner.rs"]
pub mod bridge_voice;
