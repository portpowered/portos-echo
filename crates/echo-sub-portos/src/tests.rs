use super::*;

fn step(state: &mut State, event: PortosEvent<'_>) -> Option<PortosCommand> {
    let mut out = Commands::default();
    let now = Now {
        monotonic: Duration::ZERO,
        wall: std::time::UNIX_EPOCH,
    };
    Portos::on_event(state, &mut Event::Portos(event), now, &mut out);
    assert_eq!(Portos::check(state), Ok(()));
    out.take_portos()
}

fn open(state: &mut State) -> GrantHandle {
    assert_eq!(step(state, PortosEvent::Open), None);
    state.newest().unwrap()
}

fn denied(state: &mut State, grant: GrantHandle, generation: u64, tool: &str) -> Option<PortosCommand> {
    step(
        state,
        PortosEvent::ScopeDenied {
            grant,
            generation,
            tool,
            scope: "devices:control",
        },
    )
}

#[test]
fn an_open_grant_starts_unblocked_and_asks_for_one_relink_per_block() {
    let mut state = State::default();
    let grant = open(&mut state);
    let fresh = GrantView {
        blocked: false,
        ..GrantView::RETIRED
    };
    assert_eq!(state.grant(grant), fresh);
    assert_eq!(
        step(&mut state, PortosEvent::Unauthorized { grant }),
        Some(PortosCommand::RecordRelink)
    );
    // Later unauthorized answers of the same block stay quiet.
    assert_eq!(step(&mut state, PortosEvent::Unauthorized { grant }), None);
    assert!(state.grant(grant).blocked);
    assert_eq!(step(&mut state, PortosEvent::Admit { grant, new_link: false }), None);
    assert_eq!(state.grant(grant), fresh);
    assert_eq!(step(&mut state, PortosEvent::Block { grant }), None);
    // A link already blocked the grant, so its unauthorized answer is not a new relink.
    assert_eq!(step(&mut state, PortosEvent::Unauthorized { grant }), None);
}

#[test]
fn scope_denials_record_once_per_tool_and_scope_in_the_current_generation() {
    let mut state = State::default();
    let grant = open(&mut state);
    let record = Some(PortosCommand::RecordScopeDenial);
    assert_eq!(denied(&mut state, grant, 0, "lights_on"), record);
    assert_eq!(denied(&mut state, grant, 0, "lights_on"), None);
    assert_eq!(denied(&mut state, grant, 0, "lock_door"), record);
    assert_eq!(state.grant(grant).denials, 2);
    // A new link starts generation 1 and forgets the old denials.
    assert_eq!(step(&mut state, PortosEvent::Block { grant }), None);
    assert_eq!(denied(&mut state, grant, 0, "fan_on"), None);
    assert_eq!(step(&mut state, PortosEvent::Admit { grant, new_link: true }), None);
    assert_eq!(state.grant(grant).scope_generation, 1);
    assert_eq!(state.grant(grant).denials, 0);
    // A call that started in generation 0 cannot mark generation 1.
    assert_eq!(denied(&mut state, grant, 0, "lights_on"), None);
    assert_eq!(denied(&mut state, grant, 1, "lights_on"), record);
    // The blocked and the stale denial changed nothing.
    assert_eq!(state.view().ignored, 2);
}

#[test]
fn denials_past_the_bound_are_counted_and_not_recorded() {
    let mut state = State::default();
    let grant = open(&mut state);
    for tool in 0..MAX_SCOPE_DENIALS {
        let name = format!("tool_{tool}");
        assert_eq!(
            denied(&mut state, grant, 0, &name),
            Some(PortosCommand::RecordScopeDenial)
        );
    }
    assert_eq!(denied(&mut state, grant, 0, "one_too_many"), None);
    let long = "t".repeat(MAX_TOOL_NAME + 1);
    let mut fresh = State::default();
    let other = open(&mut fresh);
    assert_eq!(denied(&mut fresh, other, 0, &long), None);
    assert_eq!(fresh.grant(other).denials, 1);
    assert_eq!(state.grant(grant).denials, 65);
}

#[test]
fn a_trace_failure_blocks_and_a_screen_failure_only_latches() {
    let mut state = State::default();
    let grant = open(&mut state);
    let screen = GrantFailure::Screen;
    assert_eq!(step(&mut state, PortosEvent::Failed { grant, part: screen }), None);
    let view = state.grant(grant);
    assert_eq!(
        (view.blocked, view.screen_failed, view.trace_failed),
        (false, true, false)
    );
    let trace = GrantFailure::Trace;
    assert_eq!(step(&mut state, PortosEvent::Failed { grant, part: trace }), None);
    let view = state.grant(grant);
    assert_eq!(
        (view.blocked, view.screen_failed, view.trace_failed),
        (true, true, true)
    );
}

#[test]
fn retired_and_evicted_grants_read_blocked_and_ignore_events() {
    let mut state = State::default();
    let first = open(&mut state);
    let mut handles = vec![first];
    for _ in 1..MAX_GRANTS {
        handles.push(open(&mut state));
    }
    assert_eq!(state.view().open, 4);
    let newest = open(&mut state);
    assert_eq!((state.view().open, state.view().evicted), (4, 1));
    // The oldest owner was evicted; its slot now holds the newest generation.
    assert_eq!(newest.index, first.index);
    assert_eq!(state.grant(first), GrantView::RETIRED);
    assert_eq!(
        step(
            &mut state,
            PortosEvent::Admit {
                grant: first,
                new_link: true
            }
        ),
        None
    );
    assert!(!state.grant(newest).blocked);
    assert_eq!(state.grant(newest).scope_generation, 0);
    assert_eq!(state.view().ignored, 1);
    let second = handles[1];
    assert_eq!(step(&mut state, PortosEvent::Close { grant: second }), None);
    assert_eq!(state.grant(second), GrantView::RETIRED);
    assert_eq!(step(&mut state, PortosEvent::Close { grant: second }), None);
    assert_eq!((state.view().open, state.view().ignored), (3, 2));
    assert_eq!(state.view().opened, 5);
}
