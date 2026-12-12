//! The voice's control events the run tests send.
use super::*;

pub(super) fn turn(started: bool) -> MediaEvent {
    let (thread, turn, answered, voice_owed) = ("thread-1".to_owned(), "turn-1".to_owned(), true, None);
    MediaEvent::control(if started {
        Event::TurnStarted { thread, turn }
    } else {
        Event::TurnCompleted {
            thread,
            turn,
            answered,
            voice_owed,
        }
    })
}

pub(super) fn said(text: &str) -> MediaEvent {
    MediaEvent::control(Event::Transcript {
        role: "assistant".into(),
        text: text.into(),
        done: false,
    })
}
