//! The lab's call milestones (ADR 0057, layer 3): the M2 Live connect journey with its credential
//! cases (`m2`) and the M3 full-duplex journey with its controlled Live peer and Wyoming ledger
//! (`m3`). The `echo-lab` binary dispatches to them; its session scenarios and admission reuse M3's
//! peer, wire ledger and configuration.
pub mod m2;
pub mod m3;

// The milestones were written inside `echo-lab`'s `lab_run::sim`, which named core's run layer and the
// sim kit at these paths; they keep them here.
use echo_lab_core::{Driver, Step, lab_validate, run_options, run_oracles, run_report};
use echo_lab_sim_kit::{controlled, observers, parse, production, selectors, trace, wire, world};

mod process {
    pub use echo_lab_sim_kit::process::*;

    // The test owners echo-lab's sim tests share; the kit's own test build cannot lend them.
    #[cfg(test)]
    pub(crate) mod owners {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../echo-lab/tests/sim_support/owners.rs"
        ));
    }
}
