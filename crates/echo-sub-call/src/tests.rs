use super::*;
use std::io::{self, Write};

fn step(state: &mut State, event: CallEvent<'_>) -> (Option<CallCommand>, Option<echo_core_api::CallPcmFrame>) {
    let mut out = Commands::default();
    let now = Now {
        monotonic: Duration::ZERO,
        wall: std::time::UNIX_EPOCH,
    };
    LiveCall::on_event(state, &mut Event::Call(event), now, &mut out);
    out.take_call().into_parts()
}

fn attach(state: &mut State) -> CallHandle {
    assert_eq!(step(state, CallEvent::PeerAttached), (None, None));
    state.view().handle.unwrap()
}

#[derive(Clone, Copy, Debug)]
enum PeerStep {
    OpenRequested,
    Setup(CallSetupStage),
    PeerConnected,
    CloseRequested,
    PeerClosed,
}

impl PeerStep {
    fn apply(self, reducer: &mut State, call: CallHandle, history: &[Self]) {
        let event = match self {
            Self::OpenRequested => CallEvent::OpenRequested { call },
            Self::Setup(stage) => CallEvent::SetupStage { call, stage },
            Self::PeerConnected => CallEvent::PeerConnected { call },
            Self::CloseRequested => CallEvent::CloseRequested { call },
            Self::PeerClosed => CallEvent::PeerClosed { call },
        };
        let before = reducer.view().phase;
        let output = step(reducer, event);
        assert_eq!(LiveCall::check(reducer), Ok(()), "{history:?} applied {self:?}");
        match self {
            Self::CloseRequested if !matches!(before, CallPhase::Closing | CallPhase::Closed) => {
                assert_eq!(output, (Some(CallCommand::ClosePeer(call)), None), "{history:?}");
                assert_eq!(reducer.view().phase, CallPhase::Closing, "{history:?}");
            }
            Self::CloseRequested | Self::PeerClosed => assert_eq!(output, (None, None), "{history:?}"),
            _ => {}
        }
    }
}

fn recover_call(state: &mut State, call: CallHandle, history: &[PeerStep]) -> CallHandle {
    use PeerStep::{CloseRequested, PeerClosed};
    for action in [CloseRequested, PeerClosed] {
        action.apply(state, call, history);
    }
    assert_eq!(
        (state.view().phase, state.view().receive),
        (CallPhase::Closed, CallReceive::Current),
        "{history:?} after close receipt"
    );
    let fresh = attach(state);
    assert_eq!(fresh.0.get(), call.0.get() + 1, "{history:?}");
    assert_eq!(state.view().phase, CallPhase::Fresh, "{history:?}");
    assert_eq!(LiveCall::check(state), Ok(()));
    fresh
}

#[test]
fn every_sequence_up_to_n_keeps_check() {
    use CallSetupStage::{AnswerApplied, AnswerReceived, SignalingStarted};
    use PeerStep::{CloseRequested, OpenRequested, PeerClosed, PeerConnected, Setup};
    const N: u32 = 5;
    let alphabet = [
        OpenRequested,
        Setup(SignalingStarted),
        Setup(AnswerReceived),
        Setup(AnswerApplied),
        PeerConnected,
        CloseRequested,
        PeerClosed,
    ];
    let mut state = State::default();
    let mut call = attach(&mut state);
    assert_eq!(LiveCall::check(&state), Ok(()));
    let mut count = 0;
    for length in 0..=N {
        for mut encoded in 0..alphabet.len().pow(length) {
            let mut history = [alphabet[0]; N as usize];
            let history = &mut history[..length as usize];
            for action in history.iter_mut().rev() {
                *action = alphabet[encoded % alphabet.len()];
                encoded /= alphabet.len();
            }
            for (index, &action) in history.iter().enumerate() {
                action.apply(&mut state, call, &history[..=index]);
            }
            call = recover_call(&mut state, call, history);
            count += 1;
        }
    }
    assert_eq!(count, 19_608);
    writeln!(
        io::stdout().lock(),
        "call sequences={count} bound={N} phase=Closed receive=Current duplicate_close_commands=0 reattach=next"
    )
    .unwrap();
}

fn apply_answer(state: &mut State, call: CallHandle) {
    for stage in [
        CallSetupStage::SignalingStarted,
        CallSetupStage::AnswerReceived,
        CallSetupStage::AnswerApplied,
    ] {
        assert_eq!(step(state, CallEvent::SetupStage { call, stage }), (None, None));
        assert_eq!(state.view().setup_stage, stage);
    }
}

#[test]
fn call_requires_signaling_and_peer_readiness_and_emits_one_close() {
    let mut state = State::default();
    let call = attach(&mut state);
    let open = CallEvent::OpenRequested { call };
    assert_eq!(step(&mut state, open), (Some(CallCommand::OpenPeer(call)), None));
    assert_eq!(step(&mut state, open), (None, None));
    step(&mut state, CallEvent::PeerConnected { call });
    assert_eq!(state.view().phase, CallPhase::Opening);
    apply_answer(&mut state, call);
    assert_eq!(state.view().phase, CallPhase::Opening);
    step(&mut state, CallEvent::PeerConnected { call });
    assert_eq!(state.view().phase, CallPhase::Connected);
    assert_eq!(state.view().setup_stage, CallSetupStage::MediaReady);

    assert_eq!(
        step(&mut state, CallEvent::PeerFailed { call }),
        (Some(CallCommand::ClosePeer(call)), None)
    );
    assert_eq!(step(&mut state, CallEvent::CloseRequested { call }), (None, None));
    step(&mut state, CallEvent::PeerClosed { call });
    assert_eq!(state.view().phase, CallPhase::Closed);
    assert_eq!(step(&mut state, open), (None, None));

    let fresh = attach(&mut state);
    assert_ne!(call, fresh);
    step(&mut state, CallEvent::PeerClosed { call });
    assert_eq!(state.view().phase, CallPhase::Fresh);
    assert_eq!(
        step(&mut state, CallEvent::CloseRequested { call: fresh }),
        (Some(CallCommand::ClosePeer(fresh)), None)
    );
    assert_eq!(step(&mut state, CallEvent::OpenRequested { call: fresh }), (None, None));
}

#[test]
fn receive_reset_fences_stale_generations_and_delivers_exact_pcm() {
    let mut state = State::default();
    let old = attach(&mut state);
    step(&mut state, CallEvent::CloseRequested { call: old });
    step(&mut state, CallEvent::PeerClosed { call: old });
    let call = attach(&mut state);
    step(&mut state, CallEvent::OpenRequested { call });
    apply_answer(&mut state, call);
    step(&mut state, CallEvent::PeerConnected { call });

    let frame = std::array::from_fn(|sample| i16::try_from(sample).unwrap() - 160);
    let audio = |generation| CallEvent::RemoteAudioFrame {
        call,
        generation,
        frame: &frame,
    };
    step(&mut state, CallEvent::RetireReceive { call });
    assert_eq!(state.view().receive, CallReceive::Retired);
    // The run adapter still observes late retired audio for drop accounting.
    assert_eq!(
        step(&mut state, audio(0)),
        (
            Some(CallCommand::DeliverRemoteAudio { call, generation: 0 }),
            Some(frame)
        )
    );
    let bump = CallEvent::BumpReceiveGeneration { call };
    assert_eq!(
        step(&mut state, bump),
        (Some(CallCommand::ResetReceive { call, generation: 1 }), None)
    );
    assert_eq!(step(&mut state, bump), (None, None));
    step(
        &mut state,
        CallEvent::ReceiveReset {
            call: old,
            generation: 1,
        },
    );
    step(&mut state, CallEvent::ReceiveReset { call, generation: 0 });
    assert_eq!(state.view().receive, CallReceive::Resetting);
    assert_eq!(step(&mut state, audio(1)), (None, None));

    step(&mut state, CallEvent::ReceiveReset { call, generation: 1 });
    assert_eq!(state.view().receive, CallReceive::Current);
    assert_eq!(step(&mut state, audio(0)), (None, None));
    assert_eq!(
        step(&mut state, audio(1)),
        (
            Some(CallCommand::DeliverRemoteAudio { call, generation: 1 }),
            Some(frame)
        )
    );
}

#[test]
fn call_world_seeded_invariant() {
    let mut state = State::default();
    let call = attach(&mut state);
    step(&mut state, CallEvent::CloseRequested { call });
    step(&mut state, CallEvent::PeerClosed { call });
    assert_eq!(LiveCall::check(&state), Ok(()));

    state.view.receive = CallReceive::Resetting;
    let broken = LiveCall::check(&state).unwrap_err();
    assert_eq!(
        broken,
        Broken {
            field: "call.receive_state",
            expected: "no reset after close",
            actual: "reset pending",
        }
    );
    state.view.receive = CallReceive::Current;
    assert_eq!(LiveCall::check(&state), Ok(()));
}
