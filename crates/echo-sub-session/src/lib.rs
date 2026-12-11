//! World's session subsystem: the portos-rs session reducer (ADR 0046) on
//! [`Event::Session`], writing to the session commands.
use echo_core_api::{Broken, CommandKind, Commands, Event, EventKind, Now, Reducer, Subsystem};
use std::time::Duration;

pub use portos_session::reducer::{BARGE_QUIET, BARGE_WINDOW, HANDBACK_GRACE, QUIET_HANDBACK_GRACE, State};

pub struct Session;

impl Subsystem for Session {
    type State = State;
    const INPUTS: &'static [EventKind] = &[EventKind::Session];
    const OUTPUTS: &'static [CommandKind] = &[
        CommandKind::StartCapture,
        CommandKind::StopCapture,
        CommandKind::EndSession,
        CommandKind::CutReply,
        CommandKind::OpenCall,
        CommandKind::CloseCall,
        CommandKind::SessionToolDecision,
    ];

    fn on_event(state: &mut State, event: &mut Event, now: Now, out: &mut Commands) {
        if let Event::Session(event) = event {
            portos_session::Session::on_event(state, event, now, out.session());
        }
    }

    fn next_deadline(state: &State) -> Option<Duration> {
        portos_session::Session::next_deadline(state)
    }

    fn check(state: &State) -> Result<(), Broken> {
        portos_session::Session::check(state)
    }
}

#[cfg(test)]
mod tests;
