//! Delegated turn and tool effect observations, commands and views (B1).
//!
//! The delegation reducer owns the admitted turn and the one pending tool
//! request of the bound tool session. The tools reducer owns the daily turn
//! budget and the in-flight tool effects. Services keep the dispatcher, the
//! transport ids, the ledger file and every task handle.
use std::num::NonZeroU64;

/// What the one pending tool request runs: a dispatched tool, or the Muse
/// gadget's local work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWork {
    Dispatch,
    Muse,
}

// The delegated turn's vocabulary comes from portos-rs (ADR 0046), over Echo's
// kinds of tool work.
pub use portos_session::delegation::{
    DelegationCommand, DelegationCommands, DelegationHandle, INTERRUPT_GRACE, MAX_TURN_ID,
};
pub type DelegationEvent<'a> = portos_session::delegation::DelegationEvent<'a, ToolWork>;
pub type PendingTool = portos_session::delegation::PendingTool<ToolWork>;
pub type DelegationView = portos_session::delegation::DelegationView<ToolWork>;

/// In-flight tool effects World tracks; four times the MCP client's sixteen
/// request slots, so overlapping calls keep running as before.
pub const MAX_EFFECTS: usize = 64;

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
