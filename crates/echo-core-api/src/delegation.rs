//! Delegated turn and tool effect observations, commands and views (B1).
//!
//! The delegation reducer owns the admitted turn and the one pending tool
//! request of the bound tool session. The tools reducer owns the daily turn
//! budget and the in-flight tool effects. Services keep the dispatcher, the
//! transport ids, the ledger file and every task handle.
use std::{num::NonZeroU64, time::Duration};

/// How long a refused or ended delegated turn has to acknowledge its interrupt.
pub const INTERRUPT_GRACE: Duration = Duration::from_secs(2);

/// The longest turn id World keeps; longer ids are never admitted upstream.
pub const MAX_TURN_ID: usize = 256;

/// In-flight tool effects World tracks; four times the MCP client's sixteen
/// request slots, so overlapping calls keep running as before.
pub const MAX_EFFECTS: usize = 64;

/// One bound tool session, the dispatcher generation of one connected call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelegationHandle(pub NonZeroU64);

/// What the one pending tool request runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWork {
    Dispatch,
    Muse,
}

#[derive(Clone, Copy)]
pub enum DelegationEvent<'a> {
    /// A tool session binds; the previous generation retires.
    Bind,
    Release {
        call: DelegationHandle,
    },
    /// The dispatcher admitted this turn.
    TurnStarted {
        call: DelegationHandle,
        turn: &'a str,
    },
    /// The daily budget refused the admitted turn.
    BudgetRefused {
        call: DelegationHandle,
    },
    /// The dispatcher accepted completion of this turn.
    TurnFinished {
        call: DelegationHandle,
        turn: &'a str,
    },
    /// A completion for this turn arrived while a request is pending.
    TurnCompleting {
        call: DelegationHandle,
        turn: &'a str,
    },
    ToolRequested {
        call: DelegationHandle,
        work: ToolWork,
    },
    /// The pending request waits for the run owner's session answer.
    SessionRequested {
        call: DelegationHandle,
    },
    CancelRequested {
        call: DelegationHandle,
    },
    /// The pending request's work finished or was cancelled.
    Settled {
        call: DelegationHandle,
        request: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelegationCommand {
    /// Interrupt the active turn once; acknowledge by `due` (World monotonic time).
    Interrupt {
        call: DelegationHandle,
        due: Duration,
    },
    Dispatch {
        call: DelegationHandle,
        request: u64,
    },
    Cancel {
        call: DelegationHandle,
        request: u64,
    },
    Answer {
        call: DelegationHandle,
        request: u64,
    },
}

#[derive(Default)]
pub struct DelegationCommands {
    pub command: Option<DelegationCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTool {
    pub request: u64,
    pub work: ToolWork,
    pub session_answer: bool,
    pub cancelled: bool,
    pub turn: String,
    pub cancelled_at: Option<Duration>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DelegationView {
    pub handle: Option<DelegationHandle>,
    pub turn_active: bool,
    pub turns: u64,
    pub refused: bool,
    pub interrupt_due: Option<Duration>,
    pub pending: Option<PendingTool>,
    pub answered: u64,
    pub ignored: u64,
}

/// One daily budget generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BudgetHandle(pub NonZeroU64);

/// One reserved tool effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectHandle(pub NonZeroU64);

/// The journal's answer to one reservation write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reservation {
    Written,
    Duplicate,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOutcome {
    Succeeded,
    ToolError,
    Failed,
    Denied,
}

#[derive(Clone, Copy)]
pub enum ToolsEvent {
    /// A new daily budget; the previous generation retires.
    OpenBudget {
        cap: u64,
    },
    /// Check a new call without spending an allowance.
    CheckCall {
        budget: BudgetHandle,
        day: u64,
    },
    /// Spend one allowance for a delegated turn.
    AdmitTurn {
        budget: BudgetHandle,
        day: u64,
    },
    /// Ask for an effect slot before writing its reservation.
    Reserve,
    Reserved {
        effect: EffectHandle,
        receipt: Reservation,
    },
    Completed {
        effect: EffectHandle,
        outcome: EffectOutcome,
    },
    /// The effect's owner went away without a completion.
    Abandoned {
        effect: EffectHandle,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsCommand {
    BudgetAdmitted,
    BudgetRefused,
    WriteReservation(EffectHandle),
    RunEffect(EffectHandle),
}

#[derive(Default)]
pub struct ToolsCommands {
    pub command: Option<ToolsCommand>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectPhase {
    Reserving,
    Running,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BudgetView {
    pub handle: Option<BudgetHandle>,
    pub cap: u64,
    pub day: Option<u64>,
    pub used: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolsView {
    pub budget: BudgetView,
    /// Effects waiting for their journal receipt.
    pub reserving: u64,
    /// Effects authorized and not yet completed.
    pub running: u64,
    pub reserved: u64,
    pub refused: u64,
    pub completed: u64,
    pub failed: u64,
    pub abandoned: u64,
    pub ignored: u64,
}
