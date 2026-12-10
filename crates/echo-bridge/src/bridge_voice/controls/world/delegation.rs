//! The controller composes the delegation and tools reducers. The tool session,
//! its daily budget and the policy's effect fence step World synchronously and
//! apply the commands after the guard is released; no borrow crosses an await.
use super::{Controller, State, pacer};
use echo_core_api::{
    BudgetHandle, Clock, Commands, DelegationCommand, DelegationEvent, DelegationHandle, DelegationView, EffectHandle,
    EffectOutcome, Event, Reservation, Subsystem, ToolsCommand, ToolsEvent,
};
use echo_sub_delegation::Delegation;
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

#[cfg(test)]
mod replay;

impl Controller {
    pub(super) fn delegation_step(&self, state: &mut State, event: DelegationEvent<'_>) -> Option<DelegationCommand> {
        let mut out = Commands::default();
        state.world.step(&mut Event::Delegation(event), &mut out);
        self.check_step(state);
        out.take_delegation()
    }

    pub(super) fn tools_step(&self, state: &mut State, event: ToolsEvent) -> Option<ToolsCommand> {
        let mut out = Commands::default();
        state.world.step(&mut Event::Tools(event), &mut out);
        self.check_step(state);
        out.take_tools()
    }

    /// The service deadline of a World monotonic instant.
    fn instant_at(&self, at: Duration) -> Instant {
        let start = self.state().world.clock.start;
        start.checked_add(at).unwrap_or(start)
    }
}

/// The voice scope's World, or a private one for a standalone component.
pub(crate) fn current() -> Arc<Controller> {
    pacer::current_controller().unwrap_or_else(Controller::new)
}

/// One tool session's lease on its delegation generation. Dropping it
/// retires the generation, so a late completion cannot reach the next call.
pub(crate) struct DelegationPort {
    world: Arc<Controller>,
    call: DelegationHandle,
}

impl DelegationPort {
    pub(crate) fn bind(world: Arc<Controller>) -> Option<Self> {
        let call = {
            let mut state = world.state();
            world.delegation_step(&mut state, DelegationEvent::Bind);
            state.delegation_answer = None;
            state.world.pacer.delegation.handle()?
        };
        Some(Self { world, call })
    }

    pub(crate) fn send<'a>(
        &self,
        event: impl FnOnce(DelegationHandle) -> DelegationEvent<'a>,
    ) -> Option<DelegationCommand> {
        self.world.delegation_step(&mut self.world.state(), event(self.call))
    }

    /// This generation's view; a retired generation reads as idle.
    pub(crate) fn view(&self) -> DelegationView {
        let view = self.world.state().world.pacer.delegation.view();
        if view.handle == Some(self.call) {
            view
        } else {
            DelegationView::default()
        }
    }

    pub(crate) fn turn(&self) -> Option<String> {
        let state = self.world.state();
        let delegation = &state.world.pacer.delegation;
        if delegation.handle() == Some(self.call) {
            delegation.turn().map(str::to_owned)
        } else {
            None
        }
    }

    pub(crate) fn is_turn(&self, turn: &str) -> bool {
        let state = self.world.state();
        let delegation = &state.world.pacer.delegation;
        delegation.handle() == Some(self.call) && delegation.turn() == Some(turn)
    }

    pub(crate) fn deadline(&self, due: Duration) -> Instant {
        self.world.instant_at(due)
    }

    pub(crate) fn cancellation_deadline(&self) -> Option<Instant> {
        let state = self.world.state();
        let delegation = &state.world.pacer.delegation;
        if delegation.handle() != Some(self.call) {
            return None;
        }
        if state.delegation_answer.is_some() {
            return Some(Instant::now());
        }
        state
            .world
            .clock
            .start
            .checked_add(Delegation::next_deadline(delegation)?)
    }

    pub(crate) fn tick_cancellation(&self) -> Option<DelegationCommand> {
        let mut state = self.world.state();
        if state.world.pacer.delegation.handle() != Some(self.call) {
            return None;
        }
        // A coincident mouth wake may already have produced this reply.
        if let Some(answer) = state.delegation_answer.take() {
            return Some(answer);
        }
        Delegation::next_deadline(&state.world.pacer.delegation)?;
        let now = state.world.clock.now();
        let mut out = Commands::default();
        Delegation::on_tick(&mut state.world.pacer.delegation, now, &mut out);
        self.world.check_step(&mut state);
        out.take_delegation()
    }
}

impl Drop for DelegationPort {
    fn drop(&mut self) {
        let mut state = self.world.state();
        if state.world.pacer.delegation.handle() == Some(self.call) {
            state.delegation_answer = None;
        }
        self.world
            .delegation_step(&mut state, DelegationEvent::Release { call: self.call });
    }
}

/// One daily budget generation; clones share its World count.
#[derive(Clone)]
pub(crate) struct BudgetPort {
    world: Arc<Controller>,
    budget: Option<BudgetHandle>,
}

impl BudgetPort {
    pub(crate) fn open(cap: u64) -> Self {
        let world = current();
        let budget = {
            let mut state = world.state();
            world.tools_step(&mut state, ToolsEvent::OpenBudget { cap });
            state.world.pacer.tools.view().budget.handle
        };
        Self { world, budget }
    }

    pub(crate) fn world(&self) -> Arc<Controller> {
        self.world.clone()
    }

    /// Check a new call without spending an allowance.
    pub(crate) fn check(&self, day: u64) -> bool {
        self.ask(|budget| ToolsEvent::CheckCall { budget, day })
    }

    /// Spend one allowance for a delegated turn.
    pub(crate) fn admit(&self, day: u64) -> bool {
        self.ask(|budget| ToolsEvent::AdmitTurn { budget, day })
    }

    fn ask(&self, event: impl FnOnce(BudgetHandle) -> ToolsEvent) -> bool {
        self.budget.is_some_and(|budget| {
            self.world.tools_step(&mut self.world.state(), event(budget)) == Some(ToolsCommand::BudgetAdmitted)
        })
    }
}

/// The policy's hold on one in-flight effect. The reservation is admitted
/// before the journal write, the effect runs only after a written receipt,
/// and a lease dropped by cancellation releases the slot as abandoned.
pub(crate) struct EffectLease {
    world: Arc<Controller>,
    effect: Option<EffectHandle>,
}

impl EffectLease {
    pub(crate) fn reserve(world: Arc<Controller>) -> Option<Self> {
        let command = world.tools_step(&mut world.state(), ToolsEvent::Reserve);
        let Some(ToolsCommand::WriteReservation(effect)) = command else {
            return None;
        };
        Some(Self {
            world,
            effect: Some(effect),
        })
    }

    /// Feed the journal's receipt back; true only when the effect may run.
    pub(crate) fn reserved(&mut self, receipt: Reservation) -> bool {
        let Some(effect) = self.effect else { return false };
        let command = self
            .world
            .tools_step(&mut self.world.state(), ToolsEvent::Reserved { effect, receipt });
        let run = command == Some(ToolsCommand::RunEffect(effect));
        if !run {
            self.effect = None;
        }
        run
    }

    pub(crate) fn complete(mut self, outcome: EffectOutcome) {
        if let Some(effect) = self.effect.take() {
            self.world
                .tools_step(&mut self.world.state(), ToolsEvent::Completed { effect, outcome });
        }
    }
}

impl Drop for EffectLease {
    fn drop(&mut self) {
        if let Some(effect) = self.effect.take() {
            self.world
                .tools_step(&mut self.world.state(), ToolsEvent::Abandoned { effect });
        }
    }
}
