use super::*;
use echo_core_api::SessionTurnEvent;
use std::num::NonZeroU64;

fn step(state: &mut State, event: SessionEvent) -> SessionCommands {
    let mut commands = Commands::default();
    let now = Now {
        monotonic: Duration::ZERO,
        wall: std::time::UNIX_EPOCH,
    };
    Session::on_event(state, &mut Event::Session(event), now, &mut commands);
    assert_eq!(Session::check(state), Ok(()));
    commands.take_session()
}

fn admitted() -> (State, SessionHandle, Duration) {
    let opened = tokio::time::Instant::now().into_std();
    let mut state = State::new(opened);
    let listen = Duration::from_secs(15);
    let session = SessionHandle {
        index: 0,
        generation: NonZeroU64::MIN,
    };
    let wake = step(
        &mut state,
        SessionEvent::Wake {
            session,
            opened,
            listen: Some(listen),
            max: Duration::from_secs(60),
            response_due: opened + listen,
            reuse_call: true,
        },
    );
    assert_eq!(wake.outcome, Some(Ok(SessionOutcome::Applied)));
    (state, session, listen)
}

#[test]
fn reply_model_counterexample() {
    let (mut state, session, listen) = admitted();
    let start = || SessionEvent::ReplyStarted { session };
    let end = || SessionEvent::ReplyEnded { session };
    let change = |state: &mut State, change| {
        let outcome = step(state, SessionEvent::Run { session, change }).outcome;
        assert_eq!(outcome, Some(Ok(SessionOutcome::Applied)));
    };

    // The wake earcon still owns the speaker. The reply begins and ends
    // before its Wyoming Play starts, so this cut cannot have a Played.
    let speech = SessionEvent::Turn(SessionTurnEvent::SpeechStarted { session });
    let due = SessionEvent::Turn(SessionTurnEvent::BargeDue {
        session,
        finished: true,
    });
    assert_eq!(step(&mut state, start()).outcome, Some(Ok(SessionOutcome::Applied)));
    assert_eq!(step(&mut state, end()).outcome, Some(Ok(SessionOutcome::FinishReply)));
    assert_eq!(step(&mut state, speech).outcome, Some(Ok(SessionOutcome::Held)));
    let mut cut = step(&mut state, due);
    assert!(matches!(cut.take_effect(), Some(SessionCommand::CutReply { .. })));
    change(&mut state, SessionChange::CutSettled { receipt_owed: false });
    change(&mut state, SessionChange::CutPlayed);
    let debt = state.pending_cut_receipts();

    // The earcon consumes its own Played before the replacement starts.
    change(&mut state, SessionChange::Listen(listen));
    change(
        &mut state,
        SessionChange::Resume {
            preserve_dispatch: false,
        },
    );
    assert_eq!(step(&mut state, start()).outcome, Some(Ok(SessionOutcome::Applied)));
    assert_eq!(step(&mut state, end()).outcome, Some(Ok(SessionOutcome::FinishReply)));
    let played = SessionEvent::ReplyPlayed {
        session,
        output_stopped: true,
    };
    let outcome = step(&mut state, played).outcome;
    assert_eq!(
        (debt, outcome, state.has_played()),
        (0, Some(Ok(SessionOutcome::Played(true))), true)
    );
}

#[test]
fn reply_cut_after_play_absorbs_one_receipt() {
    let (mut state, session, listen) = admitted();
    let start = || SessionEvent::ReplyStarted { session };
    let end = || SessionEvent::ReplyEnded { session };
    let change = |state: &mut State, change| {
        let outcome = step(state, SessionEvent::Run { session, change }).outcome;
        assert_eq!(outcome, Some(Ok(SessionOutcome::Applied)));
    };

    // Play opened, and joining the cut left its device receipt unread.
    assert_eq!(step(&mut state, start()).outcome, Some(Ok(SessionOutcome::Applied)));
    assert_eq!(step(&mut state, end()).outcome, Some(Ok(SessionOutcome::FinishReply)));
    change(&mut state, SessionChange::Cut);
    change(&mut state, SessionChange::CutSettled { receipt_owed: true });
    assert_eq!(state.pending_cut_receipts(), 1);
    change(&mut state, SessionChange::CutPlayed);
    assert_eq!(state.pending_cut_receipts(), 1);
    change(&mut state, SessionChange::Listen(listen));
    change(
        &mut state,
        SessionChange::Resume {
            preserve_dispatch: false,
        },
    );
    assert_eq!(step(&mut state, start()).outcome, Some(Ok(SessionOutcome::Applied)));
    assert_eq!(step(&mut state, end()).outcome, Some(Ok(SessionOutcome::FinishReply)));

    let played = || SessionEvent::ReplyPlayed {
        session,
        output_stopped: true,
    };
    let delayed = step(&mut state, played()).outcome;
    assert_eq!(
        (state.pending_cut_receipts(), delayed, state.has_played()),
        (0, Some(Ok(SessionOutcome::Played(false))), false)
    );
    let replacement = step(&mut state, played()).outcome;
    assert_eq!(
        (state.pending_cut_receipts(), replacement, state.has_played()),
        (0, Some(Ok(SessionOutcome::Played(true))), true)
    );
}
