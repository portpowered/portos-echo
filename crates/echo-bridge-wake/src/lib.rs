//! Layer 3 of the echo-bridge binary (ADR 0056): the session admission and parking hub and the
//! wakes that use it (`bridge_wake`), the camera and its frame bus (`bridge_camera`), the bridge's
//! speaker (`bridge_speaker`), the prompt tools (`bridge_notes`) and the Codex Cloud tools
//! (`bridge_cloud`). It depends only on `echo-bridge-core`, `echo-bridge-world`,
//! `echo-bridge-state` and `echo-bridge-host` below it, never on `echo-bridge`.
pub mod bridge_camera;
#[path = "bridge_cloud/bridge_cloud.rs"]
pub mod bridge_cloud;
#[path = "bridge_notes/notes.rs"]
pub mod bridge_notes;
pub mod bridge_speaker;
pub mod bridge_wake;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_audio, bridge_time, media};
use echo_bridge_host::bridge_operator;
use echo_bridge_state::bridge_state;
use echo_bridge_world::{bridge_trace, bridge_world, clock_receipt};
