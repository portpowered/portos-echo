use super::*;
use echo_contracts::secret::Secret;
use echo_screen_contract::caption::{CaptionLang, CaptionSegment, MAX_LINE_BYTES};
use echo_screen_contract::{ScreenFrame, UiState};
use tokio::sync::watch;

const TOKEN: &str = "synthetic-screen-pair";

fn line(line: u64, text: &str, at_ms: u64) -> CaptionEvent {
    CaptionEvent {
        sent_ms: at_ms - 100,
        at_ms,
        body: CaptionBody::Line {
            line,
            lang: CaptionLang::Und,
            segments: vec![CaptionSegment::Text { text: text.into() }],
            done: false,
        },
    }
}

fn clear(at_ms: u64) -> CaptionEvent {
    CaptionEvent {
        sent_ms: at_ms,
        at_ms,
        body: CaptionBody::Clear,
    }
}

fn sender() -> CaptionSender {
    CaptionSender::new(Arc::new(Mutex::new(Core::new(&Secret::new(TOKEN.into())))))
}

fn attach(core: &mut Core, mouth: bool, captions: bool) -> crate::screen_core::Client {
    core.attach_with(watch::channel(false).0, mouth, captions).unwrap()
}

#[test]
fn only_an_exact_captions_flag_opts_a_stream_in() {
    for (uri, expected) in [
        ("/events?token=t&captions=1", true),
        ("/events?captions=1&token=t&mouth=1", true),
        ("/events?token=t&mouth=1", false),
        ("/events?token=t&captions=0", false),
        ("/events?token=t&captions=", false),
        ("/events?token=t&caption=1", false),
        ("/events", false),
    ] {
        assert_eq!(wanted(&uri.parse().unwrap()), expected, "{uri}");
    }
}

#[tokio::test]
async fn captions_reach_only_streams_that_asked_and_take_no_frame_sequence() {
    let sender = sender();
    assert_eq!(sender.send(&line(0, "Hello.", 1000)).await, CaptionSent::default());
    let mut core = sender.core.lock().await;
    let mut plain = attach(&mut core, false, false);
    let mut lips = attach(&mut core, true, false);
    let mut captions = attach(&mut core, true, true);
    assert!(core.publish(UiState::Speaking));
    drop(core);
    assert_eq!(
        sender.send(&line(0, "Hello.", 1000)).await,
        CaptionSent {
            taken: 1,
            listening: true
        }
    );
    assert!(sender.core.lock().await.publish(UiState::Connected));
    for stream in [&mut plain, &mut lips] {
        for seq in 1..=2 {
            let frame: ScreenFrame = serde_json::from_str(&stream.frames.recv().await.unwrap().data()).unwrap();
            assert_eq!(frame.seq, seq);
        }
        assert!(stream.frames.try_recv().is_err());
    }
    assert_eq!(captions.frames.recv().await.unwrap().name(), None);
    let event = captions.frames.recv().await.unwrap();
    assert_eq!(event.name(), Some("caption"));
    assert_eq!(
        event.data(),
        r#"{"sent_ms":900,"at_ms":1000,"body":{"kind":"line","line":0,"lang":"und","segments":[{"kind":"text","text":"Hello."}],"done":false}}"#
    );
    let frame: ScreenFrame = serde_json::from_str(&captions.frames.recv().await.unwrap().data()).unwrap();
    assert_eq!(frame.seq, 2);
    // A stream that joins later gets the frame snapshot and no old caption.
    let mut late = attach(&mut *sender.core.lock().await, false, true);
    assert_eq!(late.frames.recv().await.unwrap().name(), None);
    assert!(late.frames.try_recv().is_err());
}

#[tokio::test]
async fn a_newer_copy_of_a_queued_line_replaces_it() {
    let sender = sender();
    let mut stream = attach(&mut *sender.core.lock().await, false, true);
    for (text, at) in [("The", 1000), ("The Moon", 1100), ("The Moon is far.", 1200)] {
        assert_eq!(sender.send(&line(4, text, at)).await.taken, 1);
    }
    assert_eq!(stream.frames.len(), 1);
    let only = stream.frames.recv().await.unwrap();
    assert!(only.data().contains(r#""text":"The Moon is far.""#), "{}", only.data());
    // The stream writes it, which takes the text out of the slot.
    let _ = only.event();
    // Once written, the next copy queues anew; another line queues behind it.
    assert_eq!(sender.send(&line(4, "The Moon is far. It", 1300)).await.taken, 1);
    assert_eq!(sender.send(&line(5, "It", 1300)).await.taken, 1);
    assert_eq!(sender.send(&clear(1400)).await.taken, 1);
    let names: Vec<_> = (0..3)
        .map(|_| stream.frames.try_recv().unwrap())
        .map(|event| (event.name(), event.data()))
        .collect();
    assert!(names[0].1.contains(r#""line":4"#) && names[0].1.contains("far. It"));
    assert!(names[1].1.contains(r#""line":5"#));
    assert_eq!(
        names[2],
        (
            Some("caption"),
            r#"{"sent_ms":1400,"at_ms":1400,"body":{"kind":"clear"}}"#.into()
        )
    );
    assert!(stream.frames.try_recv().is_err());
}

#[tokio::test]
async fn a_full_queue_drops_captions_never_frames() {
    let sender = sender();
    let mut stalled = attach(&mut *sender.core.lock().await, true, true);
    // Nobody reads: eight distinct lines fit before the reserve for frames.
    let mut taken = Vec::new();
    for index in 0..40 {
        taken.push(sender.send(&line(index, "x", 1000 + index)).await.taken);
    }
    assert_eq!(taken.iter().sum::<usize>(), 8);
    assert_eq!(taken[..8], [1; 8]);
    let mut core = sender.core.lock().await;
    for _ in 0..24 {
        assert!(core.publish(UiState::Speaking));
    }
    assert!(!*stalled.cancelled.borrow());
    assert_eq!(stalled.frames.len(), 32);
    drop(core);
    // The newest queued line can still be replaced in place while the queue is full.
    assert_eq!(sender.send(&line(7, "replaced", 2000)).await.taken, 1);
    // A listening screen that is behind misses it: the caller counts a drop.
    assert_eq!(
        sender.send(&line(40, "dropped", 2000)).await,
        CaptionSent {
            taken: 0,
            listening: true
        }
    );
    for index in 0..8 {
        let event = stalled.frames.recv().await.unwrap();
        assert_eq!(event.name(), Some("caption"));
        assert!(event.data().contains(&format!(r#""line":{index},"#)));
    }
    for _ in 0..24 {
        assert_eq!(stalled.frames.recv().await.unwrap().name(), None);
    }
    assert_eq!(sender.send(&line(41, "flows again", 3000)).await.taken, 1);
}

#[tokio::test]
async fn over_cap_draining_or_revoked_takes_nothing() {
    let sender = sender();
    let mut stream = attach(&mut *sender.core.lock().await, false, true);
    let over = sender.send(&line(0, &"a".repeat(MAX_LINE_BYTES + 1), 1000)).await;
    assert_eq!((over.taken, over.listening), (0, true));
    assert_eq!(sender.send(&line(1, "open", 1000)).await.taken, 1);
    sender.core.lock().await.drain();
    assert_eq!(sender.send(&line(2, "drain", 1000)).await, CaptionSent::default());
    sender.core.lock().await.revoke();
    assert_eq!(sender.send(&clear(1000)).await, CaptionSent::default());
    assert!(stream.frames.recv().await.unwrap().data().contains(r#""text":"open""#));
    assert!(stream.frames.try_recv().is_err());
}

#[tokio::test]
async fn the_served_stream_carries_named_caption_events() {
    let (states, receive) = tokio::sync::mpsc::channel(1);
    let server = crate::serve(([127, 0, 0, 1], 0).into(), Secret::new(TOKEN.into()), receive)
        .await
        .unwrap();
    states.send(UiState::Speaking).await.unwrap();
    server
        .flush(tokio::time::Instant::now() + std::time::Duration::from_secs(1))
        .await
        .unwrap();
    let mut url = reqwest::Url::parse("http://127.0.0.1/events").unwrap();
    url.set_port(Some(server.bound_addr.port())).unwrap();
    url.set_query(Some(&format!("token={TOKEN}&captions=1")));
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(url)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let mut seen = Vec::new();
    let event = line(0, "Hi.", 1000);
    while !seen.ends_with(b"\n\n") {
        seen.extend_from_slice(&response.chunk().await.unwrap().unwrap());
    }
    assert_eq!(seen, b"data: {\"seq\":1,\"state\":{\"state\":\"speaking\"}}\n\n");
    assert_eq!(server.captions().send(&event).await.taken, 1);
    seen.clear();
    while !seen.ends_with(b"\n\n") {
        seen.extend_from_slice(&response.chunk().await.unwrap().unwrap());
    }
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(
        String::from_utf8(seen).unwrap(),
        format!("event: caption\ndata: {json}\n\n")
    );
    drop(response);
    let mut server = server;
    server.shutdown().await.unwrap();
}

/// Mute publishes its frame under the core lock at the moment its caption
/// clear is sent: the clear waits for the lock and is delivered.
#[tokio::test]
async fn a_send_while_the_core_is_busy_waits_for_it_and_is_delivered() {
    let sender = sender();
    let mut stream = attach(&mut *sender.core.lock().await, false, true);
    let held = sender.core.lock().await;
    let send = tokio::spawn({
        let sender = sender.clone();
        async move { sender.send(&clear(1000)).await }
    });
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    assert!(!send.is_finished(), "the send waits while the core is held");
    drop(held);
    assert_eq!(
        send.await.unwrap(),
        CaptionSent {
            taken: 1,
            listening: true
        }
    );
    let event = stream.frames.recv().await.unwrap();
    assert_eq!(event.data(), r#"{"sent_ms":1000,"at_ms":1000,"body":{"kind":"clear"}}"#);
}
