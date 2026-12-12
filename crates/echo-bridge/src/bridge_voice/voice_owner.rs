//! The voice's owner layer (ADR 0056 layer U): admission, configuration, entry, host, runtime, kill
//! and recovery. It drives the session layer, echo-bridge-voice-session's `bridge_voice`, which this
//! module re-exports whole so `bridge_voice::*` paths keep working.
pub use echo_bridge_voice_session::bridge_voice::*;
#[path = "device/call_audio.rs"]
mod call_audio;
pub(crate) use echo_bridge_host::prompts;
#[path = "recovery/remote_admission.rs"]
mod remote_admission;
mod voice_admission;
#[cfg(test)]
pub(crate) use voice_admission::{endpoint_fixture, timer_generation_fixture};
#[path = "controls/voice_config.rs"]
mod voice_config;
#[cfg(test)]
pub(crate) use voice_config::call_instructions;
#[path = "controls/voice_entry.rs"]
pub(crate) mod voice_entry;
mod voice_host;
#[path = "controls/voice_kill.rs"]
mod voice_kill;
#[path = "recovery/voice_recovery.rs"]
mod voice_recovery;
mod voice_runtime;
pub use voice_admission::serve;
pub use voice_config::Configured;
pub use voice_entry::execute_process;
pub use voice_host::{HostOptions, with_device};
#[cfg(all(test, target_os = "linux"))]
pub(crate) use voice_host::{TEST_LAUNCHER, fixture_launch};
pub use voice_runtime::{RuntimeCompletion, RuntimeOptions, execute, execute_with_settings};
#[cfg(test)]
#[path = "codex_tests/codex_tests.rs"]
mod codex_tests;
#[cfg(test)]
#[path = "endpoint_tests/endpoint_tests.rs"]
mod endpoint_tests;
#[cfg(test)]
#[path = "../../../echo-bridge-voice-session/src/bridge_voice/recovery/tests/quiescence.rs"]
#[expect(dead_code, reason = "echo-bridge's voice tests pump with `pending` only")]
mod quiescence;
#[cfg(test)]
use crate::bridge_codex::{Event, MediaEvent};
