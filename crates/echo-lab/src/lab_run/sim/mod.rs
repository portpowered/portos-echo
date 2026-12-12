//! The sim's milestone drivers and its `--all` suite. Step parsing, the default `Sim` driver and the
//! shared building blocks are echo-lab-sim-kit's (ADR 0057); these names keep the milestones' paths.
pub(super) mod admission;
pub mod m2;
pub mod m3;
pub mod m4;
pub mod m7;
pub(super) mod mcp;
pub mod session;
pub mod suite;

use echo_lab_sim_kit::world;
pub use echo_lab_sim_kit::{Sim, controlled, fixture, observers, parse, parse_step, production, selectors, trace};

pub(super) mod process {
    pub use echo_lab_sim_kit::process::*;

    // The test owners this crate's sim tests share; the kit's own test build cannot lend them.
    #[cfg(test)]
    pub(in crate::lab_run) mod owners {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/sim_support/owners.rs"));
    }
}
