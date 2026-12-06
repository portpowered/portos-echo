//! Port OS grant status observations, commands and views (B2).
//!
//! The Port OS reducer owns each open grant's access fence: whether the
//! committed grant is blocked, the scope generation and the tool scopes Port
//! OS denied in it, and the trace and screen failure latches. The grant
//! service keeps the auth client, its keys and tokens, the operator socket,
//! the operation ids and every task handle.
use std::num::NonZeroU64;

/// Grant owners World tracks at once. Opening one more retires the oldest,
/// which then reads as blocked.
pub const MAX_GRANTS: usize = 4;

/// Denied tool scopes kept per grant; later denials are counted, not kept.
pub const MAX_SCOPE_DENIALS: usize = 64;

/// The longest tool name World keeps for a denial.
pub const MAX_TOOL_NAME: usize = 128;

/// One open grant owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantHandle {
    pub index: u8,
    pub generation: NonZeroU64,
}

/// The part of a grant owner that failed for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantFailure {
    Trace,
    Screen,
}

#[derive(Clone, Copy)]
pub enum PortosEvent<'a> {
    /// A grant owner opens. It starts unblocked with scope generation 0.
    Open,
    Close {
        grant: GrantHandle,
    },
    /// Block the committed grant: a link started, failed or was abandoned, or an unlink began.
    Block {
        grant: GrantHandle,
    },
    /// Port OS answered unauthorized. Blocks the grant; the first answer asks for a relink.
    Unauthorized {
        grant: GrantHandle,
    },
    /// The committed grant owns access again. A new link also starts the next scope generation.
    Admit {
        grant: GrantHandle,
        new_link: bool,
    },
    /// Port OS refused `tool` for missing `scope` during scope generation `generation`.
    ScopeDenied {
        grant: GrantHandle,
        generation: u64,
        tool: &'a str,
        scope: &'static str,
    },
    Failed {
        grant: GrantHandle,
        part: GrantFailure,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortosCommand {
    /// Record the first unauthorized answer since the grant was last admitted.
    RecordRelink,
    /// Record this tool scope denial; it is the first of its kind in this generation.
    RecordScopeDenial,
}

#[derive(Default)]
pub struct PortosCommands {
    pub command: Option<PortosCommand>,
}

/// One grant owner's status. A retired or unknown handle reads as blocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrantView {
    pub blocked: bool,
    pub scope_generation: u64,
    /// Distinct tool scopes denied in this generation, kept or counted.
    pub denials: u64,
    pub trace_failed: bool,
    pub screen_failed: bool,
}

impl GrantView {
    pub const RETIRED: Self = Self {
        blocked: true,
        scope_generation: 0,
        denials: 0,
        trace_failed: false,
        screen_failed: false,
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortosView {
    pub open: u64,
    pub opened: u64,
    pub evicted: u64,
    pub ignored: u64,
}
