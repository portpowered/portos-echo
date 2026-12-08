use super::*;
use echo_screen_contract::Step;

#[tokio::test(start_paused = true)]
async fn cancelling_the_displayed_signin_attempt_returns_to_setup() {
    let dir = tempfile::tempdir().unwrap();
    let trace = Trace::open(&dir.path().join("trace"), "chatgpt").unwrap();
    let screen = Presentation::new(None);
    let account = Account::new(LiveMode::Chatgpt, screen.clone(), trace);
    let setup = UiState::Setup {
        wifi: Step::Done,
        chatgpt: Step::Todo,
        portos: Step::Done,
        muted: false,
    };
    screen.setup(Some(setup.clone())).unwrap();
    account.relink(true).unwrap();
    assert!(account.relink_start());
    account.0.send_modify(|state| {
        state.deadline = Some(Instant::now() + std::time::Duration::from_secs(60));
        state.snapshot.challenge = Some(PortosChallengeV2 {
            verification_uri: "http://127.0.0.1/verify".into(),
            user_code: "DEMO-CODE".into(),
            expires_at_unix: 60,
        });
        account.project(state).unwrap();
    });
    let UiState::OpenAiSignin { attempt_id, .. } = screen.visible().unwrap() else {
        unreachable!("expected the active challenge")
    };
    account.stop_recovery(&attempt_id, false);
    assert!(!account.settle(Action::Link, &Err(Error::Control)));
    assert_eq!(screen.visible().unwrap(), setup);
    assert_eq!(account.setup_signed_in(), Some(false));
}
