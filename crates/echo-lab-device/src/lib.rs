//! The lab's device layer (ADR 0057, layer 3): the configured device journey and its wake clip and
//! on-device bridge (`device`), the Ring bench driver (`run_device`), the read-only firmware probe
//! (`lab_probe`) and touch calibration (`lab_calibrate`). The `echo-lab` binary dispatches to them.
pub mod device;
pub mod lab_calibrate;
pub mod lab_probe;
pub mod run_device;

// The drivers were written against `echo-lab`'s `lab_run`, which named core's run layer and the sim kit
// at these paths; they keep them here.
use echo_lab_core::{
    Driver, McpAction, Step, combine, lab_gate, lab_validate, run_command, run_jpeg, run_lease, run_options,
    run_oracles, run_report,
};
use echo_lab_sim_kit as sim;
