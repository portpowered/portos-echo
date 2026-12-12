//! The binary's wiring: the simulated-clock driver and the operator commands.
pub mod bridge_clock;
pub mod operator;
// The reply pacing's tests with the call's reply audio, which sits above it.
#[cfg(test)]
#[path = "bridge_runtime/bridge_pacing/playout_tests.rs"]
mod pacing_playout_tests;
#[cfg(test)]
#[path = "bridge_runtime/bridge_pacing/reply_lips_tests.rs"]
mod reply_lips_tests;
pub use crate::bridge_screen::VoiceScreen;
pub use crate::bridge_voice::voice_entry::{Control, owner_runtime};
