use super::*;
use crate::wyoming_test_support::{receive, send};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

#[tokio::test(start_paused = true)]
async fn default_queue_wrap_keeps_fifo_and_a_held_frame() {
    let (io, mut peer) = duplex(65_536);
    let mut client = WyomingClient::from_io(io, ClientOptions::default());
    let mut events = EchoLink::events(&mut client).unwrap();
    send(
        &mut peer,
        "run-pipeline",
        json!({
            "start_stage":"asr", "end_stage":"tts", "restart_on_end":false, "wake_word_name":"Computer"
        }),
        vec![],
    )
    .await;
    let Some(LinkEvent::Wake(mut run)) = events.recv().await.unwrap() else {
        unreachable!("missing wake");
    };
    let format = json!({"rate":16000,"width":2,"channels":1});
    send(&mut peer, "audio-chunk", format.clone(), vec![0, 0]).await;
    let held = MicrophoneRun::recv(&mut run).await.unwrap().unwrap();
    for start in [1_u8, 66] {
        for marker in start..start + 65 {
            send(&mut peer, "audio-chunk", format.clone(), vec![marker, 0]).await;
        }
        // Info is an ordered barrier and doesn't close or replace this run.
        let asked = async {
            assert_eq!(receive(&mut peer).await.header.r#type, "describe");
            send(&mut peer, "info", json!({"barrier":true}), vec![]).await;
        };
        let (probe, ()) = tokio::join!(client.probe(), asked);
        probe.unwrap();
        for marker in start + 1..start + 65 {
            let frame = MicrophoneRun::recv(&mut run).await.unwrap().unwrap();
            assert_eq!(frame.payload.as_ref(), [marker, 0]);
        }
        assert_eq!(held.payload.as_ref(), [0, 0]);
    }
    assert_eq!(
        MicrophoneRun::stats(&run),
        RunStats {
            received: 131,
            dropped: 2
        }
    );
    send(&mut peer, "audio-stop", serde_json::Value::Null, vec![]).await;
    assert_eq!(MicrophoneRun::recv(&mut run).await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn m1_restart_regression_wake_before_info_preserves_played() {
    for info_first in [false, true] {
        let (sender, receiver) = crate::wyoming_events::channel(32);
        let (_terminal, terminal) = tokio::sync::watch::channel(Some(crate::Error::Protocol));
        let mut events = Events::new(EventStream { receiver, terminal }, true, Speaker::default());
        let mut router = crate::wyoming_route::Router::new(sender, 16);
        let frame = crate::wyoming_test_support::frame;
        router.route(frame("info", json!({}), vec![])).unwrap();
        assert!(matches!(events.recv().await.unwrap(), Some(LinkEvent::Other)));
        router.generation = std::sync::Arc::new(());
        if info_first {
            router.route(frame("info", json!({}), vec![])).unwrap();
            assert!(matches!(events.recv().await.unwrap(), Some(LinkEvent::Other)));
        }
        router
            .route(frame(
                "run-pipeline",
                json!({"start_stage":"asr","end_stage":"tts",
            "restart_on_end":false,"wake_word_name":"Computer"}),
                vec![],
            ))
            .unwrap();
        for n in 0..10 {
            router
                .route(frame(
                    "audio-chunk",
                    json!({"rate":16000,"width":2,"channels":1}),
                    vec![n, 0],
                ))
                .unwrap();
        }
        router.route(frame("played", json!({}), vec![])).unwrap();
        router.end(Ok(()));
        drop(router);
        let Some(LinkEvent::Wake(mut run)) = events.recv().await.unwrap() else {
            unreachable!()
        };
        assert_eq!(run.wake_phrase(), "Computer");
        for n in 0..10 {
            assert_eq!(
                MicrophoneRun::recv(&mut run).await.unwrap().unwrap().payload.as_ref(),
                [n, 0]
            );
        }
        assert_eq!(MicrophoneRun::recv(&mut run).await.unwrap(), None);
        assert_eq!(
            MicrophoneRun::stats(&run),
            RunStats {
                received: 10,
                dropped: 0
            }
        );
        assert!(matches!(events.recv().await.unwrap(), Some(LinkEvent::Other)));
        assert!(matches!(events.recv().await.unwrap(), Some(LinkEvent::Played)));
        assert!(matches!(events.recv().await, Err(Error::Protocol)));
    }
}

#[tokio::test(start_paused = true)]
async fn echo_link_queued_microphone_drains_before_transport_or_protocol_failure() {
    for malformed in [false, true] {
        let (io, mut peer) = duplex(65536);
        let mut client = WyomingClient::from_io(io, ClientOptions::default());
        let mut events = EchoLink::events(&mut client).unwrap();
        let caller = async {
            let Some(LinkEvent::Wake(mut run)) = LinkEvents::recv(&mut events).await.unwrap() else {
                unreachable!()
            };
            assert_eq!(run.wake_phrase(), "Computer");
            assert_eq!(
                MicrophoneRun::recv(&mut run).await.unwrap().unwrap().payload.as_ref(),
                [1, 2]
            );
            assert_eq!(
                MicrophoneRun::stats(&run),
                RunStats {
                    received: 1,
                    dropped: 0
                }
            );
            let expected = if malformed { Error::Protocol } else { Error::Transport };
            assert_eq!(MicrophoneRun::recv(&mut run).await, Err(expected));
            assert!(matches!(
                LinkEvents::recv(&mut events).await.unwrap(),
                Some(LinkEvent::Other)
            ));
            let error = if malformed { "protocol" } else { "transport" };
            assert_eq!(dropped(&mut events).await, error);
            assert!(matches!(LinkEvents::recv(&mut events).await, Err(error) if error == expected));
        };
        let server = async {
            send(
                &mut peer,
                "run-pipeline",
                json!({"start_stage":"asr","end_stage":"tts",
                "restart_on_end":false,"wake_word_name":"Computer"}),
                vec![],
            )
            .await;
            send(
                &mut peer,
                "audio-chunk",
                json!({"rate":16000,"width":2,"channels":1}),
                vec![1, 2],
            )
            .await;
            if malformed {
                peer.write_all(b"{broken}\n").await.unwrap();
            }
            drop(peer);
        };
        tokio::join!(caller, server);
    }
}

#[tokio::test(start_paused = true)]
async fn echo_link_paused_reconnect_stays_paused_then_enabled_reconnect_registers_once() {
    let (io, peer) = duplex(65536);
    let (connections, receiver) = mpsc::channel(2);
    let receiver = std::sync::Arc::new(tokio::sync::Mutex::new(receiver));
    let mut client = WyomingClient::reconnecting(io, ClientOptions::default(), move || {
        let receiver = receiver.clone();
        async move { receiver.lock().await.recv().await.unwrap() }
    });
    let mut events = EchoLink::events(&mut client).unwrap();
    let caller = async {
        client.enable_capture(30).await.unwrap();
        EchoLink::pause(&client).await.unwrap();
        // A peer that hangs up is reported, then its replacement's readiness
        // arrives through the same retained receiver.
        assert_eq!(dropped(&mut events).await, "transport");
        assert!(matches!(
            LinkEvents::recv(&mut events).await.unwrap(),
            Some(LinkEvent::Other)
        ));
        client.probe().await.unwrap();
        assert!(matches!(
            LinkEvents::recv(&mut events).await.unwrap(),
            Some(LinkEvent::Other)
        ));
        client.enable_capture(30).await.unwrap();
        client.enable_capture(30).await.unwrap();
        assert_eq!(dropped(&mut events).await, "transport");
        assert!(matches!(
            LinkEvents::recv(&mut events).await.unwrap(),
            Some(LinkEvent::Other)
        ));
        EchoLink::close(&client).await.unwrap();
        assert!(LinkEvents::recv(&mut events).await.unwrap().is_none());
    };
    tokio::join!(caller, reconnect_server(peer, connections));
}

async fn reconnect_server(
    mut peer: tokio::io::DuplexStream,
    connections: mpsc::Sender<std::io::Result<tokio::io::DuplexStream>>,
) {
    kind(&mut peer, "run-satellite").await;
    kind(&mut peer, "hassmic-end").await;
    kind(&mut peer, "pause-satellite").await;
    drop(peer);
    let (io, mut peer) = duplex(65536);
    connections.send(Ok(io)).await.unwrap();
    send(&mut peer, "ping", json!({}), vec![]).await;
    kind(&mut peer, "describe").await;
    send(&mut peer, "info", json!({}), vec![]).await;
    kind(&mut peer, "run-satellite").await;
    drop(peer);
    let (io, mut peer) = duplex(65536);
    connections.send(Ok(io)).await.unwrap();
    kind(&mut peer, "run-satellite").await;
    send(&mut peer, "ping", json!({}), vec![]).await;
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
}

/// The next event is a drop report on an unread frame; returns its error.
async fn dropped(events: &mut Events) -> &'static str {
    let Ok(Some(LinkEvent::Dropped(dropped))) = LinkEvents::recv(events).await else {
        unreachable!("expected a drop report")
    };
    assert_eq!((dropped.frame, dropped.played_lost), ("unread", false));
    dropped.error
}

async fn kind(peer: &mut tokio::io::DuplexStream, expected: &str) {
    assert_eq!(receive(peer).await.header.r#type, expected);
}
