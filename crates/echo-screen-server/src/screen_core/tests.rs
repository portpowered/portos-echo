use super::*;
use std::future::Future;

#[tokio::test]
async fn drain_preserves_queued_failure_while_revocation_cancels() {
    for graceful in [true, false] {
        let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
        let (cancel, _) = watch::channel(false);
        let mut client = core.attach(cancel.clone()).unwrap();
        let states = [
            UiState::Listening,
            UiState::Error {
                message: "unavailable".into(),
                relink: false,
            },
        ];
        for state in &states {
            assert!(core.publish(state.clone()));
        }
        if graceful {
            core.drain();
            client.frames.close();
        } else {
            core.revoke();
        }
        assert_eq!(core.authorized("synthetic-screen-pair"), graceful);
        if graceful {
            assert!(core.attach(watch::channel(false).0).is_none());
        }
        assert_eq!(*client.cancelled.borrow(), !graceful);
        for (index, state) in states.into_iter().enumerate() {
            let frame: ScreenFrame = serde_json::from_str(&client.frames.recv().await.unwrap().data()).unwrap();
            assert_eq!(
                frame,
                ScreenFrame {
                    seq: index as u64 + 1,
                    hide_clock: false,
                    self_view: None,
                    state
                }
            );
        }
        assert!(client.frames.recv().await.is_none());
    }
}

#[tokio::test]
async fn held_pump_commits_fifo_before_ack_and_first_snapshot() {
    let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
    let (states, input) = mpsc::channel(32);
    let (requests, receipt) = mpsc::channel(32);
    let (stop, _) = watch::channel(false);
    let mut held = core.lock().await;
    assert!(held.publish(UiState::Listening));
    states.try_send(UiState::Connected).unwrap();
    states
        .try_send(UiState::Error {
            message: "relink".into(),
            relink: true,
        })
        .unwrap();
    let (ack, mut done) = tokio::sync::oneshot::channel();
    requests.try_send(ack).unwrap();
    let pump = pump(core.clone(), input, receipt, stop.clone());
    tokio::pin!(pump);
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx).is_pending())).await);
    assert!(matches!(
        done.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    let mut stale = held.attach(watch::channel(false).0).unwrap();
    let stale: ScreenFrame = serde_json::from_str(&stale.frames.recv().await.unwrap().data()).unwrap();
    assert_eq!(stale.state, UiState::Listening); // Queue admission alone reproduces the old race.
    drop(held);
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx).is_pending())).await);
    assert_eq!(done.try_recv(), Ok(()));
    let mut late = core.lock().await.attach(watch::channel(false).0).unwrap();
    let frame: ScreenFrame = serde_json::from_str(&late.frames.recv().await.unwrap().data()).unwrap();
    assert_eq!(frame.seq, 3);
    assert_eq!(
        frame.state,
        UiState::Error {
            message: "relink".into(),
            relink: true
        }
    );
    stop.send_replace(true);
    pump.await;
}

#[tokio::test]
async fn stopped_or_failed_pump_never_acknowledges() {
    for stopped in [true, false] {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let (states, input) = mpsc::channel(1);
        let (requests, receipt) = mpsc::channel(1);
        let (stop, _) = watch::channel(false);
        let mut held = core.lock().await;
        held.seq = u64::MAX;
        states.try_send(UiState::Muted).unwrap();
        let (ack, mut done) = tokio::sync::oneshot::channel();
        requests.try_send(ack).unwrap();
        let pump = pump(core.clone(), input, receipt, stop.clone());
        tokio::pin!(pump);
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx).is_pending())).await);
        if stopped {
            stop.send_replace(true);
        }
        drop(held);
        pump.await;
        assert!(matches!(
            done.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(*stop.borrow());
    }
}

#[tokio::test]
async fn cancelled_request_and_closed_request_channel_keep_state_pump_live() {
    let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
    let (states, input) = mpsc::channel(1);
    let (requests, receipt) = mpsc::channel(1);
    let (stop, _) = watch::channel(false);
    let (ack, done) = tokio::sync::oneshot::channel();
    drop(done);
    requests.try_send(ack).unwrap();
    drop(requests);
    states.try_send(UiState::Muted).unwrap();
    let pump = pump(core.clone(), input, receipt, stop.clone());
    tokio::pin!(pump);
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx).is_pending())).await);
    let mut client = core.lock().await.attach(watch::channel(false).0).unwrap();
    let frame: ScreenFrame = serde_json::from_str(&client.frames.recv().await.unwrap().data()).unwrap();
    assert_eq!(frame.state, UiState::Muted);
    states.try_send(UiState::Connected).unwrap();
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pump.as_mut().poll(cx).is_pending())).await);
    let frame: ScreenFrame = serde_json::from_str(&client.frames.recv().await.unwrap().data()).unwrap();
    assert_eq!(frame.state, UiState::Connected);
    stop.send_replace(true);
    pump.await;
}

#[tokio::test]
async fn bounded_stalled_writer_and_snapshot_sequence() {
    let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
    let mut stalled = core.attach(watch::channel(false).0).unwrap();
    let mut healthy = core.attach(watch::channel(false).0).unwrap();
    assert!(healthy.frames.try_recv().is_err());
    for seq in 1..=33 {
        assert!(core.publish(UiState::Connected));
        let wire = healthy.frames.recv().await.unwrap();
        assert_eq!(
            serde_json::from_str::<ScreenFrame>(&wire.data()).unwrap(),
            ScreenFrame {
                seq,
                hide_clock: false,
                self_view: None,
                state: UiState::Connected
            }
        );
    }
    assert!(*stalled.cancelled.borrow());
    assert_eq!(stalled.frames.len(), 32);
    assert_eq!(core.clients.len(), 1);
    let mut late = core.attach(watch::channel(false).0).unwrap();
    assert_eq!(
        serde_json::from_str::<ScreenFrame>(&late.frames.recv().await.unwrap().data())
            .unwrap()
            .seq,
        33
    );
    core.seq = u64::MAX - 1;
    assert!(core.publish(UiState::Muted));
    assert_eq!(
        serde_json::from_str::<ScreenFrame>(&healthy.frames.recv().await.unwrap().data())
            .unwrap()
            .seq,
        u64::MAX
    );
    assert!(!core.publish(UiState::Ready {
        message: "must not wrap".into()
    }));
    core.revoke();
    assert!(!core.authorized("synthetic-screen-pair"));
    assert!(*healthy.cancelled.borrow());
    assert!(healthy.frames.recv().await.is_none());
    stalled.frames.close();
}

#[test]
fn authentication_and_stream_slots() {
    let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
    assert!(core.authorized("synthetic-screen-pair"));
    assert!(!core.authorized(""));
    assert!(!core.authorized("synthetic-screen-pairs"));
    let mut clients = Vec::new();
    for _ in 0..32 {
        clients.push(core.attach(watch::channel(false).0).unwrap());
    }
    assert!(core.attach(watch::channel(false).0).is_none());
    clients.pop();
    assert!(core.attach(watch::channel(false).0).is_some());
    core.revoke();
    assert!(clients.iter().all(|client| *client.cancelled.borrow()));
}

#[tokio::test]
async fn pack_reload_is_named_bounded_and_independent_of_frame_snapshot() {
    let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
    let mut client = core.attach(watch::channel(false).0).unwrap();
    assert!(core.publish(UiState::Listening));
    assert_eq!(client.frames.recv().await.unwrap().name(), None);
    assert!(core.pack_reload(Some("local")));
    let message = client.frames.recv().await.unwrap();
    assert_eq!(message.name(), Some("screen-pack-reload"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&message.data()).unwrap(),
        serde_json::json!({"version":1,"revision":1,"active":"local"})
    );
    let mut late = core.attach(watch::channel(false).0).unwrap();
    let snapshot = late.frames.recv().await.unwrap();
    assert_eq!(snapshot.name(), None);
    assert_eq!(serde_json::from_str::<ScreenFrame>(&snapshot.data()).unwrap().seq, 1);
    assert!(late.frames.try_recv().is_err());
    core.pack_revision = 9_007_199_254_740_990;
    assert!(core.pack_reload(None));
    assert_eq!(core.pack_revision, 9_007_199_254_740_991);
    assert!(!core.pack_reload(None));
    assert!(core.publish(UiState::Muted));
    assert_eq!(core.seq, 2);
    core.drain();
    assert!(!core.pack_reload(Some("local")));
    core.revoke();
    assert!(!core.pack_reload(None));
}

#[tokio::test]
async fn clock_setting_shows_the_current_state_again_with_the_clock_hidden() {
    let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
    // Before any state there is nothing to show again.
    assert!(core.set_clock(false));
    assert!(core.set_clock(true));
    assert_eq!(core.seq, 0);
    let mut client = core.attach(watch::channel(false).0).unwrap();
    let next = |client: &mut Client| client.frames.try_recv().map(|wire| wire.data());
    assert!(core.publish(UiState::Listening));
    assert_eq!(next(&mut client).unwrap(), r#"{"seq":1,"state":{"state":"listening"}}"#);
    // Off: the same state again, next in sequence, with the clock hidden.
    assert!(core.set_clock(false));
    assert_eq!(
        next(&mut client).unwrap(),
        r#"{"seq":2,"state":{"state":"listening"},"hide_clock":true}"#
    );
    // The same value again publishes nothing; later states keep it.
    assert!(core.set_clock(false));
    assert!(next(&mut client).is_err());
    assert!(core.publish(UiState::Thinking));
    assert_eq!(
        next(&mut client).unwrap(),
        r#"{"seq":3,"state":{"state":"thinking"},"hide_clock":true}"#
    );
    // A page that opens now gets the snapshot with the clock hidden.
    let mut late = core.attach(watch::channel(false).0).unwrap();
    assert_eq!(
        next(&mut late).unwrap(),
        r#"{"seq":3,"state":{"state":"thinking"},"hide_clock":true}"#
    );
    // On again: shown at once, and the field is gone from the wire.
    assert!(core.set_clock(true));
    assert_eq!(next(&mut client).unwrap(), r#"{"seq":4,"state":{"state":"thinking"}}"#);
    assert_eq!(next(&mut late).unwrap(), r#"{"seq":4,"state":{"state":"thinking"}}"#);
}

#[test]
fn self_view_shows_the_current_state_again_with_the_preview() {
    use echo_screen_contract::{Corner, SelfView, SelfViewSize};
    let mut core = Core::new(&Secret::new("synthetic-screen-pair".into()));
    let mut client = core.attach(watch::channel(false).0).unwrap();
    let next = |client: &mut Client| client.frames.try_recv().map(|wire| wire.data());
    assert!(core.publish(UiState::Listening));
    assert_eq!(next(&mut client).unwrap(), r#"{"seq":1,"state":{"state":"listening"}}"#);
    let view = SelfView {
        visible: true,
        corner: Corner::BottomRight,
        size: SelfViewSize::Small,
    };
    assert!(core.set_self_view(Some(view)));
    assert_eq!(
        next(&mut client).unwrap(),
        r#"{"seq":2,"state":{"state":"listening"},"self_view":{"visible":true,"corner":"bottom_right","size":"small"}}"#
    );
    // The same value publishes nothing; none removes the key.
    assert!(core.set_self_view(Some(view)));
    assert!(next(&mut client).is_err());
    assert!(core.set_self_view(None));
    assert_eq!(next(&mut client).unwrap(), r#"{"seq":3,"state":{"state":"listening"}}"#);
}
