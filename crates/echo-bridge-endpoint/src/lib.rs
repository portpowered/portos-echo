//! Layer 4 of the echo-bridge binary (ADR 0056): the screen's A2UI surfaces and camera views
//! (`bridge_a2ui`), the Port OS endpoint with its pairing, screen commands and settings service
//! (`bridge_endpoint`), and the vision loop that feeds camera frames to the model (`bridge_vision`).
//! It depends only on `echo-bridge-core`, `echo-bridge-world`, `echo-bridge-state`,
//! `echo-bridge-host` and `echo-bridge-wake` below it, never on `echo-bridge`.
pub mod bridge_a2ui;
pub mod bridge_endpoint;
pub mod bridge_vision;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_private, bridge_time, media};
use echo_bridge_host::bridge_settings;
use echo_bridge_state::{bridge_connections, bridge_mcp, bridge_muse, bridge_state};
use echo_bridge_wake::{bridge_camera, bridge_wake};
use echo_bridge_world::bridge_trace;
