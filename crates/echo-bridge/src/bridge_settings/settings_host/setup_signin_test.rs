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

#[test]
fn a_settings_signout_is_traced_when_requested_and_when_settled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace");
    let account = Account::new(
        LiveMode::Chatgpt,
        Presentation::new(None),
        Trace::open(&path, "chatgpt").unwrap(),
    );
    account
        .0
        .send_modify(|state| state.snapshot.link_status = LinkStatus::Linked);
    let unlink = serde_json::from_value(json!({"version":2,"operation":"unlink","confirm":true})).unwrap();
    assert!(matches!(account.start(unlink), SettingsReply::AccountStarted(_)));
    account.settle(Action::Unlink, &Ok(()));
    let rows: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let receipts: Vec<_> = rows
        .iter()
        .map(|row| (row["event"].as_str(), row["reason"].as_str()))
        .collect();
    assert_eq!(
        receipts,
        [
            (Some("auth.signout_requested"), Some("settings")),
            (Some("auth.signed_out"), Some("settings"))
        ]
    );
}

#[test]
fn settled_account_receipts_carry_fixed_categories() {
    for (action, result, expected) in [
        (Action::Link, Ok(()), ("auth.signin_completed", None)),
        (Action::Link, Err(Error::Deadline), ("auth.signin_expired", None)),
        (
            Action::Link,
            Err(Error::Control),
            ("auth.signin_failed", Some("cancelled")),
        ),
        (Action::Unlink, Ok(()), ("auth.signed_out", Some("settings"))),
        (
            Action::Unlink,
            Err(Error::Deadline),
            ("auth.signout_failed", Some("deadline")),
        ),
        (
            Action::Unlink,
            Err(Error::Authorization),
            ("auth.signout_failed", Some("authorization")),
        ),
        (
            Action::Unlink,
            Err(Error::Unavailable),
            ("auth.signout_failed", Some("unavailable")),
        ),
    ] {
        assert_eq!(receipt(action, &result), expected);
    }
}
