//! Boot supervision policy. All time, processes and filesystem access are supplied by the host.

pub mod alexa;
pub mod apps;
pub mod firewall;
pub mod layout;
pub mod saved;
mod selection;
mod services;
mod supervisor;

pub use firewall::{Family, watch_firewall};
pub use selection::{Digest, Selection, Slot};
pub use services::ClockStatus;
pub use services::reconcile_screen;
pub use supervisor::{ChildStatus, HostOps, Log, Stop, supervise};

pub type Result<T> = std::result::Result<T, &'static str>;

/// One cold exec of the release binary on the slowest board, up to the point where our code runs. Warm it takes
/// milliseconds; on the Echo Show 5 (slow eMMC, about 1 GB RAM and mostly full swap, the CPU busy with Amazon's
/// apps) a cold exec of an 85 MB release missed 2 s three times in a row. Role launches, the clock job and the
/// park acknowledgement helper each pay one.
pub const COLD_EXEC: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Device,
    Core,
    /// Codex's shell and file tools, served to the core over loopback (ADR 0049).
    Exec,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Identity {
    pub uid: u32,
    pub real_gid: u32,
    pub effective_gid: u32,
    pub groups: &'static [u32],
    pub domain: Option<&'static str>,
}

impl Role {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Core => "core",
            Self::Exec => "exec",
        }
    }

    #[must_use]
    pub const fn identity(self) -> Identity {
        match self {
            Self::Device => Identity {
                uid: 1000,
                real_gid: 3990,
                effective_gid: 1000,
                groups: &[1000, 1005, 3003, 1004, 1002],
                domain: Some("u:r:hassmic:s0"),
            },
            Self::Core => Identity {
                uid: 9999,
                real_gid: 3990,
                effective_gid: 3990,
                groups: &[3990, 3003, 1004],
                domain: None,
            },
            // Android's `shell` uid (owner, 2026-12-01), in `inet` for the tools'
            // internet and in the core's group only to reach the home it shares.
            Self::Exec => Identity {
                uid: 2000,
                real_gid: 2000,
                effective_gid: 2000,
                groups: &[2000, 3003, 9999],
                domain: None,
            },
        }
    }
}
