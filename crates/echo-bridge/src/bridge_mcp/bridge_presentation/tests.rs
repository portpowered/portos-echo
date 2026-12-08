use super::*;
use std::future::Future;

#[test]
fn dismiss_only_acknowledges_the_visible_settings_warning_or_failure() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    let message = "Recovered settings";
    let notice = UiState::Error {
        message: message.into(),
        relink: false,
    };
    screen.settings_warning(Some(message)).unwrap();
    screen.ready().unwrap();
    assert_eq!(receive.try_recv().unwrap(), notice);

    let approval = UiState::Approval {
        id: "one".into(),
        prompt: "Approve?".into(),
        accept_label: "Allow".into(),
        deny_label: "Deny".into(),
    };
    let relink = UiState::Error {
        message: RELINK.into(),
        relink: true,
    };
    for overlay in [approval, relink] {
        screen.overlay(Some(overlay.clone())).unwrap();
        screen.dismiss().unwrap();
        screen.refresh().unwrap();
        assert_eq!(receive.try_recv().unwrap(), overlay);
        assert_eq!(receive.try_recv().unwrap(), overlay);
        screen.overlay(None).unwrap();
        assert_eq!(receive.try_recv().unwrap(), notice);
    }

    screen.dismiss().unwrap();
    screen.dismiss().unwrap();
    screen.publish(UiState::Listening).unwrap();
    screen.ready().unwrap();
    screen.refresh().unwrap();
    assert_eq!(receive.try_recv().unwrap(), live_ready());
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    assert_eq!(receive.try_recv().unwrap(), live_ready());
    assert_eq!(receive.try_recv().unwrap(), live_ready());
    assert!(receive.try_recv().is_err());
}

fn emotion() -> UiState {
    UiState::Emotion {
        name: "happy".into(),
        frame_ms: 80,
        frames: vec!["(^_^)".into(), "(^o^)".into()],
    }
}

#[tokio::test(start_paused = true)]
async fn m6_animation_expires_at_equality_without_overwriting_current_activity() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    screen.publish(UiState::Listening).unwrap();
    let deadline = Instant::now() + std::time::Duration::from_millis(160);
    screen.emotion(emotion(), deadline).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    assert_eq!(receive.try_recv().unwrap(), emotion());
    tokio::time::advance(std::time::Duration::from_millis(159)).await;
    screen.expire_emotion().unwrap();
    assert!(receive.try_recv().is_err());
    screen.emotion_deadline().await;
    assert_eq!(Instant::now(), deadline);
    screen.expire_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    screen.expire_emotion().unwrap();
    assert!(receive.try_recv().is_err());
    screen
        .emotion(emotion(), Instant::now() + std::time::Duration::from_millis(160))
        .unwrap();
    screen.publish(UiState::Speaking).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(160)).await;
    screen.expire_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), emotion());
    assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
    assert!(receive.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn m6_mute_and_mcp_overlays_discard_animation_without_replay() {
    let (send, mut receive) = mpsc::channel(32);
    let screen = Presentation::new(Some(send));
    let deadline = Instant::now() + std::time::Duration::from_millis(160);
    let prompt = UiState::Error {
        message: RELINK.into(),
        relink: true,
    };
    screen.publish(UiState::Listening).unwrap();
    screen.emotion(emotion(), deadline).unwrap();
    screen.overlay(Some(prompt.clone())).unwrap();
    screen.emotion(emotion(), deadline).unwrap();
    screen.publish(UiState::Speaking).unwrap();
    screen.overlay(None).unwrap();
    screen.emotion(emotion(), deadline).unwrap();
    screen.muted(true).unwrap();
    screen.emotion(emotion(), deadline).unwrap();
    screen.muted(false).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(160)).await;
    screen.expire_emotion().unwrap();
    screen.clear_emotion().unwrap();
    let actual: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(
        actual,
        vec![
            UiState::Listening,
            emotion(),
            prompt.clone(),
            prompt,
            UiState::Speaking,
            emotion(),
            UiState::Muted,
            UiState::Ready {
                message: "Echo Live ready".into()
            }
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn m6_cancel_and_replacement_clear_timer_and_queue_failures_stay_bounded() {
    let (send, mut receive) = mpsc::channel(1);
    let screen = Presentation::new(Some(send));
    screen.publish(UiState::Listening).unwrap();
    let deadline = Instant::now() + std::time::Duration::from_millis(160);
    assert_eq!(screen.emotion(emotion(), deadline), Err(Error::Screen));
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    screen.clear_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    screen.emotion(emotion(), deadline).unwrap();
    assert_eq!(receive.try_recv().unwrap(), emotion());
    screen.clear_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    screen.publish(UiState::Thinking).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Thinking);
    tokio::time::advance(std::time::Duration::from_millis(160)).await;
    screen.expire_emotion().unwrap();
    assert!(receive.try_recv().is_err());
    drop(receive);
    assert_eq!(screen.emotion(emotion(), deadline), Err(Error::Screen));
}

#[test]
fn unmute_emits_only_restored_idle_or_the_active_overlay() {
    let ready = UiState::Ready {
        message: "Echo Live ready".into(),
    };
    let error = UiState::Error {
        message: RELINK.into(),
        relink: true,
    };
    for base in [None, Some(UiState::Listening), Some(UiState::Speaking)] {
        for overlay in [None, Some(error.clone())] {
            let (send, mut receive) = mpsc::channel(8);
            let screen = Presentation::new(Some(send));
            if let Some(base) = base.clone() {
                screen.publish(base.clone()).unwrap();
                assert_eq!(receive.try_recv().unwrap(), base);
            }
            screen.muted(true).unwrap();
            assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
            screen.overlay(overlay.clone()).unwrap();
            assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
            screen.muted(false).unwrap();
            assert_eq!(receive.try_recv().unwrap(), overlay.unwrap_or(ready.clone()));
            assert!(receive.try_recv().is_err());
            screen.overlay(None).unwrap();
            assert_eq!(receive.try_recv().unwrap(), ready);
            assert!(receive.try_recv().is_err());
        }
    }
}

#[test]
fn mcp_prompts_and_actions_preserve_the_mute_screen_until_unmuted() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    let prompt = UiState::LinkCode {
        attempt_id: None,
        user_code: "TEST-CODE".into(),
        verification_uri: "http://127.0.0.1:1/approve".into(),
        verification_uri_complete: None,
        expires_at_unix: 1800,
    };
    screen.muted(true).unwrap();
    screen.overlay(Some(prompt.clone())).unwrap();
    screen.publish(UiState::Speaking).unwrap();
    screen.refresh().unwrap();
    for _ in 0..4 {
        assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
    }
    screen.muted(false).unwrap();
    assert_eq!(receive.try_recv().unwrap(), prompt);
    screen.muted(true).unwrap();
    screen.rejected(RELINK).unwrap();
    screen.refresh().unwrap();
    for _ in 0..3 {
        assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
    }
    screen.muted(false).unwrap();
    assert_eq!(
        receive.try_recv().unwrap(),
        UiState::Error {
            message: RELINK.into(),
            relink: true
        }
    );
    assert!(receive.try_recv().is_err());
}

#[test]
fn mcp_link_prompt_restores_run_state_and_rejection_survives_activity() {
    let (send, mut receive) = mpsc::channel(8);
    let screen = Presentation::new(Some(send));
    let prompt = UiState::LinkCode {
        attempt_id: None,
        user_code: "TEST-CODE".into(),
        verification_uri: "http://127.0.0.1:1/approve".into(),
        verification_uri_complete: None,
        expires_at_unix: 1800,
    };
    screen.overlay(Some(prompt.clone())).unwrap();
    screen.publish(UiState::Speaking).unwrap();
    screen.overlay(None).unwrap();
    screen.rejected(RELINK).unwrap();
    screen.publish(UiState::Listening).unwrap();
    assert_eq!(receive.try_recv().unwrap(), prompt);
    assert_eq!(receive.try_recv().unwrap(), prompt);
    assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
    let error = UiState::Error {
        message: RELINK.into(),
        relink: true,
    };
    assert_eq!(receive.try_recv().unwrap(), error);
    assert_eq!(receive.try_recv().unwrap(), error);
}
#[tokio::test(start_paused = true)]
async fn emotion_owner_wakes_after_idle_and_restores_connected_at_exact_deadline() {
    let (send, mut receive) = mpsc::channel(8);
    let screen = Presentation::new(Some(send));
    screen.publish(UiState::Connected).unwrap();
    assert_eq!(receive.recv().await.unwrap(), UiState::Connected);
    let expiry = screen.advance_emotion();
    tokio::pin!(expiry);
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(expiry.as_mut().poll(cx).is_pending())).await);
    screen
        .emotion(emotion(), Instant::now() + std::time::Duration::from_millis(160))
        .unwrap();
    assert_eq!(receive.recv().await.unwrap(), emotion());
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(expiry.as_mut().poll(cx).is_pending())).await);
    tokio::time::advance(std::time::Duration::from_millis(159)).await;
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(expiry.as_mut().poll(cx).is_pending())).await);
    assert!(receive.try_recv().is_err());
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    expiry.await.unwrap();
    assert_eq!(receive.recv().await.unwrap(), UiState::Connected);
    assert!(receive.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn emotion_expiry_cannot_overwrite_a_later_mute_or_relink() {
    for muted in [true, false] {
        let (send, mut receive) = mpsc::channel(8);
        let screen = Presentation::new(Some(send));
        screen
            .emotion(emotion(), Instant::now() + std::time::Duration::from_millis(160))
            .unwrap();
        assert_eq!(receive.recv().await.unwrap(), emotion());
        let expiry = screen.advance_emotion();
        tokio::pin!(expiry);
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(expiry.as_mut().poll(cx).is_pending())).await);
        let expected = if muted {
            screen.muted(true).unwrap();
            UiState::Muted
        } else {
            screen.rejected(RELINK).unwrap();
            UiState::Error {
                message: RELINK.into(),
                relink: true,
            }
        };
        assert_eq!(receive.recv().await.unwrap(), expected);
        tokio::time::advance(std::time::Duration::from_millis(160)).await;
        expiry.await.unwrap();
        assert!(receive.try_recv().is_err());
        screen.refresh().unwrap();
        assert_eq!(receive.recv().await.unwrap(), expected);
    }
}

fn later(ms: u64) -> Instant {
    Instant::now() + std::time::Duration::from_millis(ms)
}

#[tokio::test(start_paused = true)]
async fn a_face_holds_through_ordinary_activity_and_reveals_the_latest_at_its_deadline() {
    let (send, mut receive) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    screen.publish(UiState::Listening).unwrap();
    assert!(screen.show_emotion(emotion(), later(4_000)).unwrap());
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    assert_eq!(receive.try_recv().unwrap(), emotion());
    // The turn moves on under the face; none of it reaches the screen yet.
    screen.thinking().unwrap();
    screen.publish(UiState::Speaking).unwrap();
    screen.publish(UiState::Connected).unwrap();
    screen.ready().unwrap();
    screen.publish(UiState::Listening).unwrap();
    screen.publish(UiState::Speaking).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(3_999)).await;
    screen.expire_emotion().unwrap();
    assert!(receive.try_recv().is_err());
    screen.refresh().unwrap();
    assert_eq!(receive.try_recv().unwrap(), emotion());
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    screen.expire_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
    assert!(receive.try_recv().is_err());
}

/// Puts something that outranks a face on the screen.
type Cover = fn(&Presentation, UiState) -> Result<(), Error>;

#[tokio::test(start_paused = true)]
async fn errors_approvals_setup_mute_and_recovery_cover_a_face_at_once_and_end_it() {
    let approval = UiState::Approval {
        id: "one".into(),
        prompt: "Approve?".into(),
        accept_label: "Allow".into(),
        deny_label: "Deny".into(),
    };
    let error = UiState::Error {
        message: "Failed".into(),
        relink: false,
    };
    let link = UiState::LinkCode {
        attempt_id: None,
        user_code: "TEST-CODE".into(),
        verification_uri: "http://127.0.0.1:1/approve".into(),
        verification_uri_complete: None,
        expires_at_unix: 1800,
    };
    let signin = UiState::OpenAiSignin {
        attempt_id: "attempt".into(),
        user_code: "TEST-CODE".into(),
        verification_uri: "http://127.0.0.1:1/signin".into(),
        expires_at_unix: 1800,
        muted: false,
    };
    let cases: [(UiState, Cover); 5] = [
        (error, |screen, state| screen.publish(state)),
        (link.clone(), |screen, state| screen.publish(state)),
        (approval, |screen, state| screen.approval(state)),
        (link, |screen, state| screen.overlay(Some(state))),
        (signin, |screen, state| screen.openai(Some(state))),
    ];
    for (cover, apply) in cases {
        let (send, mut receive) = mpsc::channel(8);
        let screen = Presentation::new(Some(send));
        screen.publish(UiState::Speaking).unwrap();
        assert!(screen.show_emotion(emotion(), later(4_000)).unwrap());
        apply(&screen, cover.clone()).unwrap();
        assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
        assert_eq!(receive.try_recv().unwrap(), emotion());
        assert_eq!(receive.try_recv().unwrap(), cover, "covers at once");
        // While it covers, no face goes up; once it is gone, none comes back.
        assert!(!screen.show_emotion(emotion(), later(4_000)).unwrap(), "{cover:?}");
        screen.publish(UiState::Speaking).unwrap();
        screen.overlay(None).unwrap();
        screen.openai(None).unwrap();
        screen.refresh().unwrap();
        let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
        assert_eq!(shown.last(), Some(&UiState::Speaking), "{cover:?}");
        assert!(!shown.contains(&emotion()), "{cover:?}");
    }
    let (send, mut receive) = mpsc::channel(8);
    let screen = Presentation::new(Some(send));
    assert!(screen.show_emotion(emotion(), later(4_000)).unwrap());
    screen.muted(true).unwrap();
    screen.muted(false).unwrap();
    let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(shown, [emotion(), UiState::Muted, live_ready()]);
}

#[tokio::test(start_paused = true)]
async fn a_connect_qr_and_its_outcome_cover_a_face_at_once_and_end_it() {
    let qr = UiState::Connect {
        attempt_id: "connect-1".into(),
        service: "Notion".into(),
        authorization_url: "http://127.0.0.1:1/authorize".into(),
        expires_at_unix: 1800,
        muted: false,
    };
    let done = UiState::ConnectDone {
        service: "Notion".into(),
        connected: true,
        muted: false,
    };
    for (cover, until) in [(qr, None), (done, Some(later(3_000)))] {
        let (send, mut receive) = mpsc::channel(8);
        let screen = Presentation::new(Some(send));
        screen.publish(UiState::Speaking).unwrap();
        assert!(screen.show_emotion(emotion(), later(4_000)).unwrap());
        screen.connect(Some(cover.clone()), until).unwrap();
        let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
        assert_eq!(shown, [UiState::Speaking, emotion(), cover.clone()], "covers at once");
        assert_eq!(*screen.faces().borrow(), Face::Hidden);
        // While it covers, no face and no turn activity draws over it.
        assert!(!screen.show_emotion(emotion(), later(4_000)).unwrap(), "{cover:?}");
        screen.thinking().unwrap();
        assert!(receive.try_recv().is_err(), "{cover:?}");
        // Once it is gone, the face never comes back.
        if until.is_some() {
            tokio::time::advance(std::time::Duration::from_millis(3_000)).await;
            screen.expire_emotion().unwrap();
        } else {
            screen.connect(None, None).unwrap();
        }
        assert_eq!(receive.try_recv().unwrap(), UiState::Thinking, "{cover:?}");
        assert!(receive.try_recv().is_err(), "{cover:?}");
    }
}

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
    screen.publish(crate::bridge_runtime::bridge_screen::failure_state(false)).unwrap();
    let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(shown.last(), Some(&offline));
    assert!(!shown.iter().any(|state| matches!(state, UiState::Error { .. })));
}

#[tokio::test(start_paused = true)]
async fn a_fresh_wake_ends_the_face_and_listens_at_once() {
    let (send, mut receive) = mpsc::channel(8);
    let screen = Presentation::new(Some(send));
    screen.ready().unwrap();
    assert!(screen.show_emotion(emotion(), later(4_000)).unwrap());
    screen.wake().unwrap();
    let shown: Vec<_> = std::iter::from_fn(|| receive.try_recv().ok()).collect();
    assert_eq!(shown, [live_ready(), emotion(), UiState::Listening]);
    screen.publish(UiState::Speaking).unwrap();
    tokio::time::advance(std::time::Duration::from_millis(4_000)).await;
    screen.expire_emotion().unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
    assert!(receive.try_recv().is_err());
}

#[tokio::test]
async fn setup_returns_after_flows_and_respects_active_content() {
    use echo_screen_contract::Step;
    let (send, mut states) = mpsc::channel(16);
    let screen = Presentation::new(Some(send));
    let setup = UiState::Setup {
        muted: false,
        wifi: Step::Done,
        chatgpt: Step::Todo,
        portos: Step::Todo,
    };
    screen.setup(Some(setup.clone())).unwrap();
    assert_eq!(states.recv().await, Some(setup.clone()));
    for starting in [true, false] {
        let relink = UiState::OpenAiRelink {
            message: String::new(),
            starting,
            muted: false,
        };
        screen.openai(Some(relink.clone())).unwrap();
        assert_eq!(states.recv().await, Some(if starting { relink } else { setup.clone() }));
    }
    let prompt = UiState::Approval {
        id: "fixture".into(),
        prompt: String::new(),
        accept_label: "Allow".into(),
        deny_label: "Deny".into(),
    };
    screen.overlay(Some(prompt.clone())).unwrap();
    assert_eq!(states.recv().await, Some(prompt));
    screen.overlay(None).unwrap();
    assert_eq!(states.recv().await, Some(setup.clone()));
    screen.wake().unwrap();
    assert_eq!(states.recv().await, Some(UiState::Listening));
    screen.muted(true).unwrap();
    assert!(matches!(states.recv().await, Some(UiState::Setup { muted: true, .. })));
}
