//! The lab's shared run layer (ADR 0057, layer 1): the step vocabulary and driver trait, run
//! options, the report, child control, oracles and the scenario schema. Drivers build on it.
pub mod lab_gate;
pub mod lab_validate;
pub mod run_command;
pub mod run_jpeg;
pub mod run_lease;
pub mod run_options;
pub mod run_oracles;
pub mod run_report;
pub mod scenario_ids;
mod step;

pub use step::{Driver, EndpointAction, McpAction, McpControl, Step, combine, dispatch};
