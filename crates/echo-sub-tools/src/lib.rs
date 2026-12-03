//! The daily delegated-turn budget and the in-flight tool effects.
//!
//! The service owns the ledger file, its durable key set, approvals and the
//! effects themselves. World admits each effect before its reservation is
//! written, runs it only after a written reservation and records the
//! completion. Overlapping effects keep running side by side, up to
//! `MAX_EFFECTS`. An unknown or retired handle changes nothing but the ignored
//! count, so a late completion can never authorize or clear another effect.
use echo_core_api::{
    Broken, BudgetHandle, BudgetView, CommandKind, Commands, EffectHandle, EffectOutcome, EffectPhase, Event,
    EventKind, MAX_EFFECTS, Now, Reservation, Subsystem, ToolsCommand, ToolsEvent, ToolsView,
};
use std::{num::NonZeroU64, time::Duration};

pub struct Tools;

type Slot = Option<(EffectHandle, EffectPhase)>;

#[derive(Debug)]
pub struct State {
    view: ToolsView,
    budgets: u64,
    effects: u64,
    slots: [Slot; MAX_EFFECTS],
}

impl Default for State {
    fn default() -> Self {
        Self {
            view: ToolsView::default(),
            budgets: 0,
            effects: 0,
            slots: [None; MAX_EFFECTS],
        }
    }
}

fn next(counter: &mut u64) -> Option<NonZeroU64> {
    let value = counter.checked_add(1).and_then(NonZeroU64::new)?;
    *counter = value.get();
    Some(value)
}

fn bump(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

impl State {
    #[must_use]
    pub fn view(&self) -> ToolsView {
        self.view
    }

    fn apply(&mut self, event: ToolsEvent, out: &mut Option<ToolsCommand>) {
        let applied = match event {
            ToolsEvent::OpenBudget { cap } => self.open_budget(cap),
            ToolsEvent::CheckCall { budget, day } => self.budget(budget, day, false, out),
            ToolsEvent::AdmitTurn { budget, day } => self.budget(budget, day, true, out),
            ToolsEvent::Reserve => self.reserve(out),
            ToolsEvent::Reserved { effect, receipt } => self.reserved(effect, receipt, out),
            ToolsEvent::Completed { effect, outcome } => self.completed(effect, outcome),
            ToolsEvent::Abandoned { effect } => {
                self.release(effect, EffectPhase::Reserving, true) || self.release(effect, EffectPhase::Running, true)
            }
        };
        if !applied {
            bump(&mut self.view.ignored);
        }
    }

    fn open_budget(&mut self, cap: u64) -> bool {
        let Some(handle) = next(&mut self.budgets) else {
            return false;
        };
        self.view.budget = BudgetView {
            handle: Some(BudgetHandle(handle)),
            cap,
            day: None,
            used: 0,
        };
        true
    }

    /// Refuse an exhausted day or a clock moving to an earlier day; a new
    /// day resets the count. Spending is only for admitted turns.
    fn budget(&mut self, handle: BudgetHandle, day: u64, spend: bool, out: &mut Option<ToolsCommand>) -> bool {
        *out = Some(ToolsCommand::BudgetRefused);
        let budget = &mut self.view.budget;
        if budget.handle != Some(handle) {
            return false;
        }
        if budget.day.is_some_and(|previous| day < previous) {
            return true;
        }
        if budget.day != Some(day) {
            budget.day = Some(day);
            budget.used = 0;
        }
        if budget.used >= budget.cap {
            return true;
        }
        if spend {
            budget.used += 1;
        }
        *out = Some(ToolsCommand::BudgetAdmitted);
        true
    }

    fn reserve(&mut self, out: &mut Option<ToolsCommand>) -> bool {
        let Some(free) = self.slots.iter().position(Option::is_none) else {
            bump(&mut self.view.refused);
            return true;
        };
        let Some(effect) = next(&mut self.effects) else {
            return false;
        };
        let effect = EffectHandle(effect);
        self.slots[free] = Some((effect, EffectPhase::Reserving));
        self.count();
        *out = Some(ToolsCommand::WriteReservation(effect));
        true
    }

    fn reserved(&mut self, effect: EffectHandle, receipt: Reservation, out: &mut Option<ToolsCommand>) -> bool {
        let Some(slot) = self.find(effect, EffectPhase::Reserving) else {
            return false;
        };
        match receipt {
            Reservation::Written => {
                self.slots[slot] = Some((effect, EffectPhase::Running));
                bump(&mut self.view.reserved);
                *out = Some(ToolsCommand::RunEffect(effect));
            }
            Reservation::Duplicate => {
                self.slots[slot] = None;
                bump(&mut self.view.refused);
            }
            Reservation::Failed => {
                self.slots[slot] = None;
                bump(&mut self.view.failed);
            }
        }
        self.count();
        true
    }

    fn completed(&mut self, effect: EffectHandle, outcome: EffectOutcome) -> bool {
        if !self.release(effect, EffectPhase::Running, false) {
            return false;
        }
        bump(match outcome {
            EffectOutcome::Succeeded | EffectOutcome::ToolError => &mut self.view.completed,
            EffectOutcome::Failed => &mut self.view.failed,
            EffectOutcome::Denied => &mut self.view.refused,
        });
        true
    }

    fn release(&mut self, effect: EffectHandle, phase: EffectPhase, abandoned: bool) -> bool {
        let Some(slot) = self.find(effect, phase) else {
            return false;
        };
        self.slots[slot] = None;
        self.count();
        if abandoned {
            bump(&mut self.view.abandoned);
        }
        true
    }

    fn find(&self, effect: EffectHandle, phase: EffectPhase) -> Option<usize> {
        self.slots.iter().position(|slot| *slot == Some((effect, phase)))
    }

    fn in_phase(&self, phase: EffectPhase) -> u64 {
        let count = self.slots.iter().flatten().filter(|(_, held)| *held == phase).count();
        u64::try_from(count).unwrap_or(u64::MAX)
    }

    fn count(&mut self) {
        self.view.reserving = self.in_phase(EffectPhase::Reserving);
        self.view.running = self.in_phase(EffectPhase::Running);
    }
}

impl Subsystem for Tools {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Tools];
    const OUTPUTS: &'static [CommandKind] = &[
        CommandKind::BudgetOutcome,
        CommandKind::WriteReservation,
        CommandKind::RunEffect,
    ];

    fn on_event(state: &mut State, event: &mut Event<'_>, _now: Now, out: &mut Commands) {
        if let Event::Tools(event) = event {
            state.apply(*event, &mut out.tools().command);
        }
    }

    fn next_deadline(_state: &State) -> Option<Duration> {
        None
    }

    fn check(state: &State) -> Result<(), Broken> {
        let budget = state.view.budget;
        if budget.handle.is_none() && (budget.used != 0 || budget.day.is_some()) {
            return Err(Broken {
                field: "tools.budget",
                expected: "no spend without a budget",
                actual: "spent",
            });
        }
        if budget.used > budget.cap {
            return Err(Broken {
                field: "tools.budget",
                expected: "spend within the cap",
                actual: "over cap",
            });
        }
        if state
            .slots
            .iter()
            .flatten()
            .any(|(EffectHandle(effect), _)| effect.get() > state.effects)
        {
            return Err(Broken {
                field: "tools.effect",
                expected: "issued effect",
                actual: "future handle",
            });
        }
        if (state.view.reserving, state.view.running)
            != (
                state.in_phase(EffectPhase::Reserving),
                state.in_phase(EffectPhase::Running),
            )
        {
            return Err(Broken {
                field: "tools.in_flight",
                expected: "counts match the effect table",
                actual: "stale count",
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
