use super::*;
use echo_core_api::{DelegationCommand, DelegationEvent, INTERRUPT_GRACE};

fn at(millis: u64) -> Now {
    Now {
        monotonic: Duration::from_millis(millis),
        wall: std::time::UNIX_EPOCH,
    }
}

#[test]
fn delegation_events_reach_the_reducer_and_ticks_settle_a_cancelled_request() {
    let mut state = State::default();
    let mut out = Commands::default();
    Delegation::on_event(&mut state, &mut Event::TraceFailed, at(0), &mut out);
    assert_eq!(state.handle(), None);

    let mut step = |state: &mut State, event: DelegationEvent<'_>, millis| {
        Delegation::on_event(state, &mut Event::Delegation(event), at(millis), &mut out);
        assert_eq!(Delegation::check(state), Ok(()));
        out.take_delegation()
    };
    assert_eq!(step(&mut state, DelegationEvent::Bind, 0), None);
    let call = state.handle().unwrap();
    step(&mut state, DelegationEvent::TurnStarted { call, turn: "turn-1" }, 1);
    let work = ToolWork::Muse;
    assert_eq!(
        step(&mut state, DelegationEvent::ToolRequested { call, work }, 2),
        Some(DelegationCommand::Dispatch { call, request: 1 })
    );
    assert_eq!(state.view().pending.map(|pending| pending.work), Some(ToolWork::Muse));
    assert_eq!(
        step(&mut state, DelegationEvent::CancelRequested { call }, 3),
        Some(DelegationCommand::Cancel { call, request: 1 })
    );

    let due = Duration::from_millis(3).saturating_add(INTERRUPT_GRACE);
    assert_eq!(Delegation::next_deadline(&state), Some(due));
    let mut out = Commands::default();
    Delegation::on_tick(&mut state, at(3 + 2000), &mut out);
    assert_eq!(
        out.take_delegation(),
        Some(DelegationCommand::Answer { call, request: 1 })
    );
    assert_eq!(Delegation::next_deadline(&state), None);
}
