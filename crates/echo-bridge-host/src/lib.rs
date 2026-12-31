//! Layer 2's host half of the echo-bridge binary (ADR 0056): the screen's settings host and store
//! (`bridge_settings`), the operator commands and the Codex host configuration (`bridge_operator`),
//! the command-line input (`bridge_input`), the runner skills (`runner_skills`), the prompts
//! (`prompts`) and the owner-only home files they read (`notes_files`). It depends only on
//! `echo-bridge-core`, `echo-bridge-world` and `echo-bridge-state` below it, never on `echo-bridge`.
pub mod bridge_input;
pub mod bridge_operator;
#[path = "bridge_settings/bridge_settings.rs"]
pub mod bridge_settings;
pub mod notes_files;
#[path = "prompts/prompts.rs"]
pub mod prompts;
pub mod runner_skills;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_private, bridge_time};
use echo_bridge_state::{bridge_connections, bridge_mcp, bridge_muse, bridge_state};
use echo_bridge_world::{bridge_presentation, bridge_trace};
