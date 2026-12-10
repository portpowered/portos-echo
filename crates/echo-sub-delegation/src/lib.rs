//! The bound tool session's admitted delegated turn and its one pending request.
//!
//! The service keeps the dispatcher, the wire request id and the work future.
//! World keeps the turn identity, the budget refusal, the interrupt deadline
//! and a per-generation request ordinal. A completion from a retired
//! generation or an earlier request changes nothing but the ignored count.
use echo_core_api::{
    Broken, CommandKind, Commands, DelegationCommand, DelegationEvent, DelegationHandle, DelegationView, Event,
    EventKind, INTERRUPT_GRACE, MAX_TURN_ID, Now, PendingTool, Subsystem, ToolWork,
};
use std::{num::NonZeroU64, time::Duration};

pub struct Delegation;

#[derive(Debug, Default)]
pub struct State {
    generation: u64,
    view: DelegationView,
    turn: String,
    next_request: u64,
}

impl State {
    #[must_use]
    pub fn view(&self) -> DelegationView {
        self.view.clone()
    }

    /// The admitted turn of the bound session, if any.
    #[must_use]
    pub fn turn(&self) -> Option<&str> {
        self.view.turn_active.then_some(self.turn.as_str())
    }

    fn bind(&mut self) {
        let Some(generation) = self.generation.checked_add(1).and_then(NonZeroU64::new) else {
            return;
        };
        self.generation = generation.get();
        self.reset(Some(DelegationHandle(generation)));
    }

    fn reset(&mut self, handle: Option<DelegationHandle>) {
        self.view = DelegationView {
            handle,
            turns: self.view.turns,
            answered: self.view.answered,
            ignored: self.view.ignored,
            ..DelegationView::default()
        };
        self.turn.clear();
        self.next_request = 0;
    }

    fn apply(&mut self, event: DelegationEvent<'_>, now: Duration, out: &mut Option<DelegationCommand>) {
        let call = match event {
            DelegationEvent::Bind => return self.bind(),
            DelegationEvent::Release { call }
            | DelegationEvent::TurnStarted { call, .. }
            | DelegationEvent::BudgetRefused { call }
            | DelegationEvent::TurnFinished { call, .. }
            | DelegationEvent::TurnCompleting { call, .. }
            | DelegationEvent::ToolRequested { call, .. }
            | DelegationEvent::SessionRequested { call }
            | DelegationEvent::CancelRequested { call }
            | DelegationEvent::Settled { call, .. } => call,
        };
        if self.view.handle != Some(call) || !self.current(event, now, out) {
            self.view.ignored = self.view.ignored.saturating_add(1);
        }
    }

    /// Apply an event of the bound generation; false when it changes nothing.
    fn current(&mut self, event: DelegationEvent<'_>, now: Duration, out: &mut Option<DelegationCommand>) -> bool {
        match event {
            DelegationEvent::Bind => false,
            DelegationEvent::Release { .. } => {
                self.reset(None);
                true
            }
            DelegationEvent::TurnStarted { turn, .. } => self.start(turn),
            DelegationEvent::BudgetRefused { call } => self.refuse(call, now, out),
            DelegationEvent::TurnFinished { turn, .. } => self.finish(turn),
            DelegationEvent::TurnCompleting { call, turn } => self.turn() == Some(turn) && self.cancel(call, out),
            DelegationEvent::ToolRequested { call, work } => self.request(call, work, out),
            DelegationEvent::SessionRequested { .. } => self.view.pending.as_mut().is_some_and(|pending| {
                pending.session_answer = true;
                true
            }),
            DelegationEvent::CancelRequested { call } => self.cancel(call, out),
            DelegationEvent::Settled { call, request } => self.settle(call, request, out),
        }
    }

    fn start(&mut self, turn: &str) -> bool {
        if self.view.turn_active || turn.is_empty() || turn.len() > MAX_TURN_ID {
            return false;
        }
        turn.clone_into(&mut self.turn);
        self.view.turn_active = true;
        self.view.turns = self.view.turns.saturating_add(1);
        true
    }

    fn refuse(&mut self, call: DelegationHandle, now: Duration, out: &mut Option<DelegationCommand>) -> bool {
        if !self.view.turn_active || self.view.refused {
            return false;
        }
        let due = now.saturating_add(INTERRUPT_GRACE);
        self.view.refused = true;
        self.view.interrupt_due = Some(due);
        *out = Some(DelegationCommand::Interrupt { call, due });
        true
    }

    fn finish(&mut self, turn: &str) -> bool {
        if self.turn() != Some(turn) {
            return false;
        }
        self.turn.clear();
        self.view.turn_active = false;
        self.view.refused = false;
        self.view.interrupt_due = None;
        true
    }

    fn request(&mut self, call: DelegationHandle, work: ToolWork, out: &mut Option<DelegationCommand>) -> bool {
        if self.view.pending.is_some() {
            return false;
        }
        let Some(request) = self.next_request.checked_add(1) else {
            return false;
        };
        self.next_request = request;
        self.view.pending = Some(PendingTool {
            request,
            work,
            session_answer: false,
            cancelled: false,
            turn: self.turn.clone(),
            cancelled_at: None,
        });
        *out = Some(DelegationCommand::Dispatch { call, request });
        true
    }

    fn cancel(&mut self, call: DelegationHandle, out: &mut Option<DelegationCommand>) -> bool {
        let Some(pending) = self.view.pending.as_mut().filter(|pending| !pending.cancelled) else {
            return false;
        };
        pending.cancelled = true;
        *out = Some(DelegationCommand::Cancel {
            call,
            request: pending.request,
        });
        true
    }

    fn settle(&mut self, call: DelegationHandle, request: u64, out: &mut Option<DelegationCommand>) -> bool {
        if self
            .view
            .pending
            .as_ref()
            .is_none_or(|pending| pending.request != request)
        {
            return false;
        }
        self.view.pending = None;
        self.view.answered = self.view.answered.saturating_add(1);
        *out = Some(DelegationCommand::Answer { call, request });
        true
    }
}

fn broken(field: &'static str, expected: &'static str, actual: &'static str) -> Result<(), Broken> {
    Err(Broken {
        field,
        expected,
        actual,
    })
}

impl Subsystem for Delegation {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Delegation];
    const OUTPUTS: &'static [CommandKind] = &[
        CommandKind::Interrupt,
        CommandKind::DispatchTool,
        CommandKind::CancelTool,
        CommandKind::AnswerTool,
    ];

    fn on_event(state: &mut State, event: &mut Event<'_>, now: Now, out: &mut Commands) {
        if let Event::Delegation(event) = event {
            state.apply(*event, now.monotonic, &mut out.delegation().command);
        }
    }

    /// The interrupt deadline is enforced at the service's RPC fence.
    fn next_deadline(_state: &State) -> Option<Duration> {
        None
    }

    fn check(state: &State) -> Result<(), Broken> {
        let view = &state.view;
        if view.turn_active == state.turn.is_empty() {
            return broken("delegation.turn", "identity only while active", "mismatch");
        }
        if view.handle.is_none() && (view.turn_active || view.pending.is_some()) {
            return broken("delegation.handle", "unbound session idle", "turn or request held");
        }
        if view.refused != view.interrupt_due.is_some() || (view.refused && !view.turn_active) {
            return broken("delegation.refused", "one interrupt for the active turn", "mismatch");
        }
        if view
            .pending
            .as_ref()
            .is_some_and(|pending| pending.request > state.next_request)
        {
            return broken("delegation.pending", "issued request", "future ordinal");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
