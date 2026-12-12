//! T1 checks the device wire and link events with an in-memory peer.
use super::*;
use crate::wyoming_test_support::{receive, send};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::{
    io::{DuplexStream, duplex},
    time::{Instant, advance},
};

const WINDOW: Duration = Duration::from_secs(2);
const FIRST: &str = "00000000-0000-4000-8000-000000000001";
const SECOND: &str = "00000000-0000-4000-8000-000000000002";

async fn request(client: &WyomingClient, peer: &mut DuplexStream, request_id: &Arc<str>) {
    let deadline = (Instant::now() + WINDOW).into_std();
    EchoLink::request_remote_capture(client, Arc::downgrade(request_id), deadline)
        .await
        .unwrap();
    let frame = receive(peer).await;
    assert_eq!(
        frame.typed().unwrap(),
        WyomingEvent::Other("hassmic-start-run".into(), json!({"requestId": request_id.as_ref()}))
    );
}

async fn pipeline(peer: &mut DuplexStream, request_id: Option<Value>) {
    let mut data = json!({"start_stage": "asr", "end_stage": "tts", "restart_on_end": false});
    // hassmic names the wake word only for its own wake; a requested run
    // carries the id instead (echo-device `a_client_run_echoes_its_request_id_once`).
    match request_id {
        Some(request_id) => data["requestId"] = request_id,
        None => data["wake_word_name"] = json!("Computer"),
    }
    send(peer, "run-pipeline", data, vec![]).await;
}

async fn setup() -> (WyomingClient, Events, DuplexStream) {
    let (io, mut peer) = duplex(65536);
    let mut client = WyomingClient::from_io(io, ClientOptions::default());
    let events = EchoLink::events(&mut client).unwrap();
    client.enable_capture(30).await.unwrap();
    assert_eq!(receive(&mut peer).await.header.r#type, "run-satellite");
    (client, events, peer)
}

#[tokio::test(start_paused = true)]
async fn remote_capture_requires_live_id_and_preserves_independent_wake() {
    let (client, mut events, mut peer) = setup().await;
    let first: Arc<str> = FIRST.into();
    request(&client, &mut peer, &first).await;
    advance(WINDOW).await;
    pipeline(&mut peer, Some(json!(FIRST))).await;
    assert!(matches!(
        events.recv().await.unwrap(),
        Some(LinkEvent::StaleRemoteCapture)
    ));
    send(
        &mut peer,
        "audio-chunk",
        json!({"rate":16000,"width":2,"channels":1}),
        vec![7, 0],
    )
    .await;
    assert!(matches!(
        events.recv().await.unwrap(),
        Some(LinkEvent::MicrophoneDropped(1))
    ));

    let second: Arc<str> = SECOND.into();
    request(&client, &mut peer, &second).await;
    pipeline(&mut peer, None).await;
    let Some(LinkEvent::Wake(local)) = events.recv().await.unwrap() else {
        unreachable!()
    };
    assert_eq!(local.wake_phrase(), "Computer");
    drop(local);
    for stale in [json!(FIRST), Value::Null] {
        pipeline(&mut peer, Some(stale)).await;
        assert!(matches!(
            events.recv().await.unwrap(),
            Some(LinkEvent::StaleRemoteCapture)
        ));
    }
    pipeline(&mut peer, Some(json!(SECOND))).await;
    let Some(LinkEvent::RemoteCapture { request_id, mut run }) = events.recv().await.unwrap() else {
        unreachable!()
    };
    assert_eq!(request_id, SECOND);
    send(
        &mut peer,
        "audio-chunk",
        json!({"rate":16000,"width":2,"channels":1}),
        vec![8, 0],
    )
    .await;
    assert_eq!(run.recv().await.unwrap().unwrap().payload.as_ref(), [8, 0]);
}

#[tokio::test(start_paused = true)]
async fn dropping_remote_capture_reservation_discards_an_in_window_response() {
    let (client, mut events, mut peer) = setup().await;
    let id: Arc<str> = FIRST.into();
    request(&client, &mut peer, &id).await;
    drop(id);
    pipeline(&mut peer, Some(json!(FIRST))).await;
    assert!(matches!(
        events.recv().await.unwrap(),
        Some(LinkEvent::StaleRemoteCapture)
    ));
    EchoLink::end_run(&client).await.unwrap();
    let mut no_end_frame = std::pin::pin!(receive(&mut peer));
    std::future::poll_fn(|cx| {
        assert!(no_end_frame.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
}

/// hassmic refuses a client run while its own is open: the bridge answers
/// `Busy` without writing the request, and asks again once it ended the run.
#[tokio::test(start_paused = true)]
async fn remote_capture_is_refused_while_the_device_run_is_open() {
    let (client, mut events, mut peer) = setup().await;
    pipeline(&mut peer, None).await;
    let Some(LinkEvent::Wake(run)) = events.recv().await.unwrap() else {
        unreachable!()
    };
    drop(run);
    let id: Arc<str> = FIRST.into();
    let deadline = (Instant::now() + WINDOW).into_std();
    let refused = EchoLink::request_remote_capture(&client, Arc::downgrade(&id), deadline).await;
    assert_eq!(refused, Err(Error::Busy));
    EchoLink::end_run(&client).await.unwrap();
    assert_eq!(receive(&mut peer).await.header.r#type, "hassmic-end");
    request(&client, &mut peer, &id).await;
}

/// A requested run's handle dropping is the bridge's listen window ending: the
/// device is told to end that run, so its microphone stops, and can be asked
/// again. Dropping a run from the device's own wake ends nothing (above).
#[tokio::test(start_paused = true)]
async fn dropping_a_requested_run_ends_the_device_run() {
    let (client, mut events, mut peer) = setup().await;
    let id: Arc<str> = FIRST.into();
    request(&client, &mut peer, &id).await;
    pipeline(&mut peer, Some(json!(FIRST))).await;
    let Some(LinkEvent::RemoteCapture { run, .. }) = events.recv().await.unwrap() else {
        unreachable!()
    };
    drop(run);
    let ended = tokio::time::timeout(WINDOW, receive(&mut peer)).await;
    assert_eq!(ended.expect("the device run ends").header.r#type, "hassmic-end");
    request(&client, &mut peer, &id).await;
}

/// The window can lapse while a reply plays: hassmic-end would abort that
/// reply (`core_duplex_end`), so the run ends as soon as the reply settles.
#[tokio::test(start_paused = true)]
async fn a_run_dropped_during_a_reply_ends_when_it_settles() {
    let (client, mut events, mut peer) = setup().await;
    let id: Arc<str> = FIRST.into();
    request(&client, &mut peer, &id).await;
    pipeline(&mut peer, Some(json!(FIRST))).await;
    let Some(LinkEvent::RemoteCapture { run, .. }) = events.recv().await.unwrap() else {
        unreachable!()
    };
    let (frames, rx) = tokio::sync::mpsc::channel(1);
    drop(frames);
    let format = serde_json::from_value(json!({"rate":24000,"width":2,"channels":1})).unwrap();
    let device = async {
        for expected in ["audio-start", "audio-stop"] {
            assert_eq!(receive(&mut peer).await.header.r#type, expected);
        }
        drop(run);
        let quiet = tokio::time::timeout(Duration::from_millis(1), receive(&mut peer));
        assert!(quiet.await.is_err(), "a playing reply keeps the run");
        // The device still streams: no one hears it, and the bridge is told.
        let format = json!({"rate":16000,"width":2,"channels":1});
        send(&mut peer, "audio-chunk", format, vec![7, 0]).await;
        send(&mut peer, "played", json!(null), vec![]).await;
    };
    let (played, ()) = tokio::join!(client.play(format, rx), device);
    played.unwrap();
    let mut lost = 0;
    while let Some(event) = events.recv().await.unwrap() {
        match event {
            LinkEvent::MicrophoneDropped(count) => lost += count,
            LinkEvent::Played => break,
            _ => {}
        }
    }
    assert_eq!(lost, 1);
    assert_eq!(receive(&mut peer).await.header.r#type, "hassmic-end");
    request(&client, &mut peer, &id).await;
}

/// A device that hangs up while a reply's `played` is owed: the trace must say
/// the receipt was lost, not just that the link went.
#[tokio::test(start_paused = true)]
async fn a_drop_while_played_is_owed_reports_the_lost_receipt() {
    let (client, mut events, mut peer) = setup().await;
    let (frames, rx) = tokio::sync::mpsc::channel(1);
    drop(frames);
    let format = serde_json::from_value(json!({"rate":24000,"width":2,"channels":1})).unwrap();
    let device = async {
        for expected in ["audio-start", "audio-stop"] {
            assert_eq!(receive(&mut peer).await.header.r#type, expected);
        }
        drop(peer);
    };
    let (played, ()) = tokio::join!(client.play(format, rx), device);
    assert!(played.is_err());
    let lost = echo_link::LinkDrop {
        frame: "unread",
        error: "transport",
        played_lost: true,
    };
    assert!(matches!(events.recv().await, Ok(Some(LinkEvent::Dropped(d))) if d == lost));
}
