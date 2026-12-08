//! Dismissing a failure, and the setup card standing in for one offline.
use super::*;

#[test]
fn a_dismissed_failure_stays_hidden_until_the_next_wake() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    let failure = crate::bridge_runtime::bridge_screen::failure_state(false);
    screen.publish(failure.clone()).unwrap();
    screen.dismiss().unwrap();
    // The retry loop republishes the same failure; the screen keeps it dismissed.
    screen.publish(failure.clone()).unwrap();
    screen.wake().unwrap();
    screen.publish(failure.clone()).unwrap();
    let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(shown, [failure.clone(), live_ready(), UiState::Listening, failure]);
}

#[test]
fn without_wifi_the_setup_card_replaces_a_failed_wake() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    let offline = UiState::Setup {
        muted: false,
        wifi: Step::Todo,
        chatgpt: Step::Done,
        portos: Step::Done,
    };
    screen.setup(Some(offline.clone())).unwrap();
    screen.wake().unwrap();
    screen
        .publish(crate::bridge_runtime::bridge_screen::failure_state(false))
        .unwrap();
    let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(shown.last(), Some(&offline));
    assert!(!shown.iter().any(|state| matches!(state, UiState::Error { .. })));
}
