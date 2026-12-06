use super::*;
use echo_contracts::secret::Secret;
use std::{future::Future, task::Poll};

const URI: &str = "/settings/v1?token=synthetic-screen-pair";

struct Fixture {
    dispatch: SettingsDispatch,
    inbox: mpsc::Receiver<SettingsRequest>,
    stop: watch::Sender<bool>,
    drain: watch::Sender<Option<tokio::time::Instant>>,
}

fn fixture() -> Fixture {
    let (host, inbox) = mpsc::channel(1);
    let (stop, stop_rx) = watch::channel(false);
    let (drain, drain_rx) = watch::channel(None);
    Fixture {
        dispatch: SettingsDispatch {
            core: Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into())))),
            stop: stop_rx,
            drain: drain_rx,
            host: Some(host),
        },
        inbox,
        stop,
        drain,
    }
}

#[tokio::test]
async fn settings_cancelled_before_commit_never_invokes_host() {
    let mut fixture = fixture();
    let request = {
        let sending = fixture
            .dispatch
            .clone()
            .send(URI.parse().unwrap(), SettingsOperation::Snapshot);
        tokio::pin!(sending);
        assert!(std::future::poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx).is_pending())).await);
        fixture.inbox.recv().await.unwrap()
    };
    request.commit(|_| unreachable!("cancelled work ran")).await;
}

#[tokio::test]
async fn settings_saturation_has_no_hidden_retry_or_extra_dispatch() {
    let mut fixture = fixture();
    let first = fixture
        .dispatch
        .clone()
        .send(URI.parse().unwrap(), SettingsOperation::Snapshot);
    tokio::pin!(first);
    assert!(std::future::poll_fn(|cx| Poll::Ready(first.as_mut().poll(cx).is_pending())).await);
    let refused = fixture
        .dispatch
        .clone()
        .send(URI.parse().unwrap(), SettingsOperation::Snapshot)
        .await;
    assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
    let held = fixture.inbox.recv().await.unwrap();
    assert!(matches!(
        fixture.inbox.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    drop(held);
    assert_eq!(first.await.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn settings_stop_and_drain_cancel_queued_commit() {
    for stop in [true, false] {
        let mut fixture = fixture();
        let sending = fixture
            .dispatch
            .clone()
            .send(URI.parse().unwrap(), SettingsOperation::Snapshot);
        tokio::pin!(sending);
        assert!(std::future::poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx).is_pending())).await);
        let request = fixture.inbox.recv().await.unwrap();
        if stop {
            fixture.stop.send_replace(true);
        } else {
            fixture.drain.send_replace(Some(tokio::time::Instant::now()));
        }
        request.commit(|_| unreachable!("stopped work ran")).await;
        assert_eq!(sending.await.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}

#[tokio::test]
async fn settings_installer_notification_rechecks_lifetime_before_host_commit() {
    for signal in 0..3 {
        let mut fixture = fixture();
        let sending = fixture
            .dispatch
            .clone()
            .dispatch(None, SettingsOperation::Snapshot, true);
        tokio::pin!(sending);
        assert!(std::future::poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx).is_pending())).await);
        let request = fixture.inbox.recv().await.unwrap();
        match signal {
            0 => {
                fixture.stop.send_replace(true);
            }
            1 => {
                fixture.drain.send_replace(Some(tokio::time::Instant::now()));
            }
            _ => fixture.dispatch.core.lock().await.revoke(),
        }
        request
            .commit(|_| unreachable!("cancelled installer notification reached host"))
            .await;
        assert_eq!(sending.await.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(fixture.dispatch.core.lock().await.pack_revision, 0);
    }
}

#[tokio::test]
async fn settings_installer_notification_waits_for_bounded_host_capacity() {
    let mut fixture = fixture();
    let first = fixture
        .dispatch
        .clone()
        .send(URI.parse().unwrap(), SettingsOperation::Snapshot);
    tokio::pin!(first);
    assert!(std::future::poll_fn(|cx| Poll::Ready(first.as_mut().poll(cx).is_pending())).await);
    let installed = fixture
        .dispatch
        .clone()
        .dispatch(None, SettingsOperation::Snapshot, true);
    tokio::pin!(installed);
    assert!(std::future::poll_fn(|cx| Poll::Ready(installed.as_mut().poll(cx).is_pending())).await);
    fixture
        .inbox
        .recv()
        .await
        .unwrap()
        .commit(|_| SettingsReply::InvalidPackSelection)
        .await;
    assert_eq!(first.await.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(std::future::poll_fn(|cx| Poll::Ready(installed.as_mut().poll(cx).is_pending())).await);
    fixture
        .inbox
        .recv()
        .await
        .unwrap()
        .commit(|_| SettingsReply::InvalidPackSelection)
        .await;
    assert_eq!(installed.await.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(matches!(
        fixture.inbox.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
}

/// One Settings V2 save of `clock`, answered by the host with `reply`.
async fn save_clock(fixture: &mut Fixture, clock: bool, reply: SettingsReply) -> StatusCode {
    let patch: SettingsPatchV2 = serde_json::from_value(serde_json::json!({
        "version": 2,
        "settings": {"screen": {"clock": clock}},
    }))
    .unwrap();
    let sending = fixture.dispatch.clone().send(
        "/settings/v2?token=synthetic-screen-pair".parse().unwrap(),
        SettingsOperation::SaveV2(patch),
    );
    tokio::pin!(sending);
    assert!(std::future::poll_fn(|cx| Poll::Ready(sending.as_mut().poll(cx).is_pending())).await);
    fixture.inbox.recv().await.unwrap().commit(|_| reply).await;
    sending.await.status()
}

#[tokio::test]
async fn settings_saved_clock_reaches_open_pages_at_once_and_a_refused_one_does_not() {
    use echo_screen_contract::UiState;
    use echo_screen_contract::settings_v2::SettingsVersionV2;
    let mut fixture = fixture();
    let mut page = {
        let mut core = fixture.dispatch.core.lock().await;
        let page = core.attach(watch::channel(false).0).unwrap();
        assert!(core.publish(UiState::Connected));
        page
    };
    let mut next = || page.frames.try_recv().map(|wire| wire.data());
    assert_eq!(next().unwrap(), r#"{"seq":1,"state":{"state":"connected"}}"#);
    let refused = SettingsReply::InvalidV2(SettingsErrorV2 {
        version: SettingsVersionV2,
        message: "screen".into(),
    });
    assert_eq!(
        save_clock(&mut fixture, false, refused).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert!(next().is_err(), "a refused save changes nothing");
    let saved = SettingsReply::SavedV2(SaveResultV2 {
        version: SettingsVersionV2,
        restart_pending: false,
    });
    assert_eq!(save_clock(&mut fixture, false, saved).await, StatusCode::OK);
    assert_eq!(
        next().unwrap(),
        r#"{"seq":2,"state":{"state":"connected"},"hide_clock":true}"#
    );
    assert!(next().is_err());
}
