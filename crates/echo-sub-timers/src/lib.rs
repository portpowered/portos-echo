//! The core tick's own record.
//!
//! World runs the core tick at the earliest deadline its subsystems report and
//! never more often than once per `CORE_TICK`. This reducer counts the ticks
//! and keeps the last one, which spaces the next.
use echo_core_api::{
    Broken, CommandKind, Commands, Event, EventKind, Now, Subsystem, TimersCommand, TimersEvent, TimersView,
};
use std::time::Duration;

pub struct Timers;

#[derive(Debug, Default)]
pub struct State {
    view: TimersView,
    deadline: Option<Duration>,
}

impl State {
    #[must_use]
    pub fn view(&self) -> TimersView {
        self.view
    }

    /// Project the earliest deadline from the service that owns the timer entries.
    pub fn set_deadline(&mut self, deadline: Option<Duration>) {
        self.deadline = deadline;
    }
}

impl Subsystem for Timers {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Timers];
    const OUTPUTS: &'static [CommandKind] = &[CommandKind::DeliverWake, CommandKind::CancelSession];

    fn on_event(_state: &mut State, event: &mut Event<'_>, _now: Now, out: &mut Commands) {
        match event {
            Event::Timers(TimersEvent::Due { id, .. }) => out.timer(TimersCommand::DeliverWake { id: (*id).clone() }),
            Event::Timers(TimersEvent::SessionEnded) => out.timer(TimersCommand::CancelSession),
            _ => {}
        }
    }

    fn on_tick(state: &mut State, now: Now, _out: &mut Commands) {
        state.view.ticks = state.view.ticks.saturating_add(1);
        state.view.last = Some(now.monotonic);
        if state.deadline.is_some_and(|due| due <= now.monotonic) {
            state.deadline = None;
        }
    }

    fn next_deadline(state: &State) -> Option<Duration> {
        state.deadline
    }

    fn check(state: &State) -> Result<(), Broken> {
        if state.view.last.is_some() != (state.view.ticks > 0) {
            return Err(Broken {
                field: "timers.last",
                expected: "present exactly after the first tick",
                actual: "mismatch",
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
