use super::*;

fn step(state: &mut State, event: DelegationEvent<'_>, at: u64) -> Option<DelegationCommand> {
    let mut out = Commands::default();
    let now = Now {
        monotonic: Duration::from_millis(at),
        wall: std::time::UNIX_EPOCH,
    };
    Delegation::on_event(state, &mut Event::Delegation(event), now, &mut out);
    assert_eq!(Delegation::check(state), Ok(()));
    out.take_delegation()
}

fn bind(state: &mut State) -> DelegationHandle {
    assert_eq!(step(state, DelegationEvent::Bind, 0), None);
    state.view().handle.unwrap()
}

#[test]
fn one_turn_one_request_one_answer() {
    let mut state = State::default();
    let call = bind(&mut state);
    assert_eq!(
        step(&mut state, DelegationEvent::TurnStarted { call, turn: "turn-1" }, 1),
        None
    );
    assert_eq!(state.turn(), Some("turn-1"));
    let request = DelegationEvent::ToolRequested {
        call,
        work: ToolWork::Dispatch,
    };
    assert_eq!(
        step(&mut state, request, 2),
        Some(DelegationCommand::Dispatch { call, request: 1 })
    );
    // Single flight: a second request while one is pending is not admitted.
    assert_eq!(step(&mut state, request, 3), None);
    assert_eq!(state.view().ignored, 1);
    assert_eq!(
        step(&mut state, DelegationEvent::Settled { call, request: 1 }, 4),
        Some(DelegationCommand::Answer { call, request: 1 })
    );
    // A duplicate completion is not answered twice.
    assert_eq!(step(&mut state, DelegationEvent::Settled { call, request: 1 }, 5), None);
    assert_eq!(state.view().answered, 1);
    assert_eq!(
        step(&mut state, DelegationEvent::TurnFinished { call, turn: "turn-1" }, 6),
        None
    );
    assert_eq!(state.turn(), None);
    assert_eq!(state.view().turns, 1);
}

#[test]
fn budget_refusal_interrupts_once_with_the_grace_deadline() {
    let mut state = State::default();
    let call = bind(&mut state);
    assert_eq!(step(&mut state, DelegationEvent::BudgetRefused { call }, 1), None);
    step(&mut state, DelegationEvent::TurnStarted { call, turn: "turn-1" }, 2);
    assert_eq!(
        step(&mut state, DelegationEvent::BudgetRefused { call }, 10),
        Some(DelegationCommand::Interrupt {
            call,
            due: Duration::from_millis(2_010)
        })
    );
    assert_eq!(step(&mut state, DelegationEvent::BudgetRefused { call }, 11), None);
    assert_eq!(state.view().interrupt_due, Some(Duration::from_millis(2_010)));
    step(&mut state, DelegationEvent::TurnFinished { call, turn: "turn-1" }, 12);
    assert_eq!(state.view().interrupt_due, None);
    assert!(!state.view().refused);
}

#[test]
fn completion_of_the_active_turn_cancels_the_pending_request_once() {
    let mut state = State::default();
    let call = bind(&mut state);
    step(&mut state, DelegationEvent::TurnStarted { call, turn: "turn-1" }, 1);
    let work = ToolWork::Muse;
    step(&mut state, DelegationEvent::ToolRequested { call, work }, 2);
    let foreign = DelegationEvent::TurnCompleting { call, turn: "turn-2" };
    assert_eq!(step(&mut state, foreign, 3), None);
    let completing = DelegationEvent::TurnCompleting { call, turn: "turn-1" };
    assert_eq!(
        step(&mut state, completing, 4),
        Some(DelegationCommand::Cancel { call, request: 1 })
    );
    assert_eq!(step(&mut state, completing, 5), None);
    assert_eq!(step(&mut state, DelegationEvent::CancelRequested { call }, 6), None);
    assert!(state.view().pending.unwrap().cancelled);
    assert_eq!(
        step(&mut state, DelegationEvent::Settled { call, request: 1 }, 7),
        Some(DelegationCommand::Answer { call, request: 1 })
    );
}

#[test]
fn a_retired_generation_changes_nothing() {
    let mut state = State::default();
    let old = bind(&mut state);
    step(
        &mut state,
        DelegationEvent::TurnStarted {
            call: old,
            turn: "turn-1",
        },
        1,
    );
    let work = ToolWork::Dispatch;
    step(&mut state, DelegationEvent::ToolRequested { call: old, work }, 2);
    let new = bind(&mut state);
    assert_ne!(old, new);
    assert_eq!(state.view().pending, None);
    assert_eq!(state.turn(), None);
    let before = state.view();
    for event in [
        DelegationEvent::Settled { call: old, request: 1 },
        DelegationEvent::TurnStarted {
            call: old,
            turn: "turn-9",
        },
        DelegationEvent::ToolRequested { call: old, work },
        DelegationEvent::CancelRequested { call: old },
        DelegationEvent::Release { call: old },
    ] {
        assert_eq!(step(&mut state, event, 3), None);
    }
    assert_eq!(state.view().handle, Some(new));
    assert_eq!(state.view().ignored, before.ignored + 5);
    step(&mut state, DelegationEvent::Release { call: new }, 4);
    assert_eq!(state.view().handle, None);
}

#[test]
fn session_answer_marks_only_a_pending_request() {
    let mut state = State::default();
    let call = bind(&mut state);
    assert_eq!(step(&mut state, DelegationEvent::SessionRequested { call }, 1), None);
    assert_eq!(state.view().ignored, 1);
    let work = ToolWork::Dispatch;
    step(&mut state, DelegationEvent::ToolRequested { call, work }, 2);
    step(&mut state, DelegationEvent::SessionRequested { call }, 3);
    assert!(state.view().pending.unwrap().session_answer);
}

#[test]
fn turn_ids_are_bounded() {
    let mut state = State::default();
    let call = bind(&mut state);
    let long = "t".repeat(MAX_TURN_ID + 1);
    step(&mut state, DelegationEvent::TurnStarted { call, turn: &long }, 1);
    step(&mut state, DelegationEvent::TurnStarted { call, turn: "" }, 1);
    assert_eq!(state.turn(), None);
    assert_eq!(state.view().ignored, 2);
}
