//! World's delegation subsystem: the portos-rs delegation reducer (ADR 0046)
//! over Echo's [`ToolWork`], on [`Event::Delegation`].
use echo_core_api::{Broken, CommandKind, Commands, Event, EventKind, Now, Reducer, Subsystem, ToolWork};
use std::time::Duration;

/// The bound tool session's admitted delegated turn and its one pending request.
pub type State = portos_session::delegation::State<ToolWork>;

type Reduce = portos_session::Delegation<ToolWork>;

pub struct Delegation;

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
            Reduce::on_event(state, event, now, out.delegation());
        }
    }

    fn on_tick(state: &mut State, now: Now, out: &mut Commands) {
        Reduce::on_tick(state, now, out.delegation());
    }

    /// The interrupt deadline is enforced separately at the service's RPC fence.
    fn next_deadline(state: &State) -> Option<Duration> {
        Reduce::next_deadline(state)
    }

    fn check(state: &State) -> Result<(), Broken> {
        Reduce::check(state)
    }
}

#[cfg(test)]
mod tests;
