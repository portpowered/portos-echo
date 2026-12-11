use super::*;
use echo_core_api::{Clock, PausedClock, TimersCommand, TimersEvent, TimersView, WakeId};
use std::time::UNIX_EPOCH;

#[test]
fn timers_events_reach_the_reducer_and_the_tick_is_recorded() {
    let mut clock = PausedClock::new(UNIX_EPOCH);
    let mut state = State::default();
    let mut out = Commands::default();
    Timers::on_event(&mut state, &mut Event::TraceFailed, clock.now(), &mut out);
    assert_eq!(out.take_timer(), None);

    let id = WakeId("w_7".into());
    let mut due = Event::Timers(TimersEvent::Due {
        id: &id,
        session: false,
    });
    Timers::on_event(&mut state, &mut due, clock.now(), &mut out);
    assert_eq!(out.take_timer(), Some(TimersCommand::DeliverWake { id }));
    let mut ended = Event::Timers(TimersEvent::SessionEnded);
    Timers::on_event(&mut state, &mut ended, clock.now(), &mut out);
    assert_eq!(out.take_timer(), Some(TimersCommand::CancelSession));

    let deadline = Duration::from_millis(30);
    state.set_deadline(Some(deadline));
    assert_eq!(Timers::next_deadline(&state), Some(deadline));
    clock.advance(deadline);
    Timers::on_tick(&mut state, clock.now(), &mut out);
    assert_eq!(
        state.view(),
        TimersView {
            ticks: 1,
            last: Some(deadline),
        }
    );
    assert_eq!(Timers::next_deadline(&state), None);
    assert_eq!(Timers::check(&state), Ok(()));
}
