//! The core tick's own record.
//!
//! World runs the core tick at the earliest deadline its subsystems report and
//! never more often than once per `CORE_TICK`. This reducer counts the ticks
//! and keeps the last one, which spaces the next. The cron service's due
//! events join it when that service lands.
use echo_core_api::{Broken, CommandKind, Commands, Event, EventKind, Now, Subsystem, TimersView};
use std::time::Duration;

pub struct Timers;

#[derive(Debug, Default)]
pub struct State {
    view: TimersView,
}

impl State {
    #[must_use]
    pub fn view(&self) -> TimersView {
        self.view
    }
}

impl Subsystem for Timers {
    type State = State;
    const INPUTS: &'static [EventKind] = &[];
    const OUTPUTS: &'static [CommandKind] = &[];

    fn on_event(_state: &mut State, _event: &mut Event<'_>, _now: Now, _out: &mut Commands) {}

    fn on_tick(state: &mut State, now: Now, _out: &mut Commands) {
        state.view.ticks = state.view.ticks.saturating_add(1);
        state.view.last = Some(now.monotonic);
    }

    /// No timer is armed until the cron service posts one.
    fn next_deadline(_state: &State) -> Option<Duration> {
        None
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
