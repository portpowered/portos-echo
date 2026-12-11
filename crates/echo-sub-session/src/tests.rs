use super::*;
use echo_core_api::{SessionCommand, SessionEvent, SessionHandle, SessionOutcome};
use std::num::NonZeroU64;

#[test]
fn session_events_reach_the_reducer_and_others_do_not() {
    let epoch = tokio::time::Instant::now().into_std();
    let mut state = State::new(epoch);
    let now = Now {
        monotonic: Duration::ZERO,
        wall: std::time::UNIX_EPOCH,
    };
    let mut out = Commands::default();
    Session::on_event(&mut state, &mut Event::TraceFailed, now, &mut out);
    assert!(out.take_session().outcome.is_none());

    let session = SessionHandle {
        index: 0,
        generation: NonZeroU64::MIN,
    };
    let wake = SessionEvent::Wake {
        session,
        opened: epoch,
        listen: None,
        max: Duration::from_secs(60),
        response_due: epoch + Duration::from_secs(5),
        reuse_call: false,
    };
    Session::on_event(&mut state, &mut Event::Session(wake), now, &mut out);
    let mut commands = out.take_session();
    assert_eq!(commands.outcome, Some(Ok(SessionOutcome::Applied)));
    assert!(commands.take_effect() == Some(SessionCommand::StartCapture { session }));
    assert_eq!(state.view().session, Some(session));
    // The run's deadlines start once its call opens.
    assert_eq!(Session::next_deadline(&state), None);
    let opened = SessionEvent::CallOpened { session };
    Session::on_event(&mut state, &mut Event::Session(opened), now, &mut out);
    assert_eq!(out.take_session().outcome, Some(Ok(SessionOutcome::Applied)));
    assert!(Session::next_deadline(&state).is_some());
    assert_eq!(Session::check(&state), Ok(()));
}
