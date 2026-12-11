//! World's timers subsystem: the portos-rs core tick reducer (ADR 0046) on
//! [`Event::Timers`].
//!
//! World runs the core tick at the earliest deadline its subsystems report and
//! never more often than once per `CORE_TICK`. The reducer counts the ticks
//! and keeps the last one, which spaces the next.
use echo_core_api::{Broken, CommandKind, Commands, Event, EventKind, Now, Reducer, Subsystem};
use std::time::Duration;

pub use portos_timers::State;

pub struct Timers;

impl Subsystem for Timers {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Timers];
    const OUTPUTS: &'static [CommandKind] = &[CommandKind::DeliverWake, CommandKind::CancelSession];

    fn on_event(state: &mut State, event: &mut Event<'_>, now: Now, out: &mut Commands) {
        if let Event::Timers(event) = event {
            let mut command = None;
            portos_timers::Timers::on_event(state, event, now, &mut command);
            if let Some(command) = command {
                out.timer(command);
            }
        }
    }

    fn on_tick(state: &mut State, now: Now, _out: &mut Commands) {
        portos_timers::Timers::on_tick(state, now, &mut None);
    }

    fn next_deadline(state: &State) -> Option<Duration> {
        portos_timers::Timers::next_deadline(state)
    }

    fn check(state: &State) -> Result<(), Broken> {
        portos_timers::Timers::check(state)
    }
}

#[cfg(test)]
mod tests;
