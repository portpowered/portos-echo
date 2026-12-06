//! A Port OS text start: the run has no device microphone and no device run.
//! T1 on memory ports, and T3 on the real Wyoming wire to a fake hassmic on
//! 127.0.0.1. Both on paused time.
use super::*;
use crate::bridge_endpoint::remote_start;
use crate::bridge_voice::retained_link::{Capture, Retained};
use echo_contracts::wyoming::{Decoder, Event as Frame, Header, encode};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// The Live voice is clocked by the call's input audio: it answers the
/// appended text only once it hears the call. The text start's call hears
/// one silent frame every 20 ms, then the answer plays and the run completes.
#[tokio::test(start_paused = true)]
async fn text_start_feeds_the_call_paced_silence_so_the_voice_answers() {
    let observer = Observer::default();
    let retained = Retained::new(FakeConnector::new(observer.clone()));
    let mut link = retained.connect().await.unwrap();
    let mut events = link.events().unwrap();
    let (mut port, tx) = port();
    let sent = port.sent.clone();
    let played = Cell::new(0);
    let mut work = Box::pin(remote_start::text_fixture().scope(run(
        &link,
        &mut events,
        Capture::Silent,
        &mut port,
        guard(None),
        std::future::pending(),
        |notice| {
            played.set(played.get() + usize::from(matches!(notice, Notice::ReplyPlayed)));
            Ok(())
        },
    )));
    pending(work.as_mut()).await;
    tick(work.as_mut(), 10).await;
    {
        let heard = sent.lock().unwrap();
        // One frame per 20 ms of the 200 ms.
        assert_eq!(heard.len(), 10);
        assert!(heard.iter().flatten().all(|&sample| sample == 0));
    }
    send(&tx, answer()).await;
    play(work.as_mut(), &observer).await;
    let stats = work.await.unwrap();
    assert_eq!((stats.reply_received, stats.reply_sent), (12, 12));
    assert_eq!(played.get(), 1);
}

/// A text start whose call fails while its reply is open. The reply has no
/// device run, so the cut must end it rather than flush it: hassmic -D keeps a
/// flushed reply speaking for good, and ignores every wake after it.
#[tokio::test(start_paused = true)]
async fn t3_text_start_whose_call_fails_mid_reply_leaves_hassmic_ready_for_the_next_wake() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (connector, _) = crate::bridge_world::connector(listener.local_addr().unwrap().into(), false).unwrap();
    let retained = Retained::new(connector);
    let (mut link, mut satellite) = tokio::join!(
        async {
            let link = retained.connect().await.unwrap();
            link.enable_capture(30).await.unwrap();
            link
        },
        async {
            let mut satellite = Satellite::accept(&listener).await;
            satellite.until("run-satellite").await;
            satellite.send("info", json!({})).await;
            satellite
        },
    );
    let mut events = link.events().unwrap();
    let (mut port, tx) = port();
    let work = remote_start::text_fixture().scope(run(
        &link,
        &mut events,
        Capture::Silent,
        &mut port,
        guard(None),
        std::future::pending(),
        |_| Ok(()),
    ));
    let script = async {
        assert_eq!(satellite.until("audio-start").await, ["audio-start"]);
        tx.send(Err(Error::Unavailable)).await.unwrap();
        let wire = satellite.until("hassmic-end").await;
        satellite.send("played", json!({})).await;
        wire
    };
    let (result, wire) = tokio::join!(work, script);
    assert_eq!(result, Err(Error::Unavailable));
    assert_eq!(wire, ["hassmic-end"]);
    satellite.wake().await;
    loop {
        match events.recv().await.unwrap().unwrap() {
            LinkEvent::Wake(_) => break,
            LinkEvent::Played | LinkEvent::Other => (),
            _ => unreachable!("only the reply's Played precedes the wake"),
        }
    }
}

/// The reply rules of hassmic -D (`third_party/hassmic/src/hassmic/main.c`).
/// audio-start speaks. hassmic-flush aborts the audio, but outside a run the
/// Echo stays SPEAKING (`playback_thread`, `Q_ABORT`). hassmic-end and audio-stop
/// finish only a reply still live (`core_duplex_end`, `core_tts_end`), and
/// pause-satellite finishes any (`core_link_pause`). A wake while SPEAKING is
/// left to the client and starts no run (`trigger`).
struct Satellite {
    wire: TcpStream,
    decoder: Decoder,
    frames: VecDeque<Frame>,
    speaking: bool,
    live: bool,
}

impl Satellite {
    async fn accept(listener: &TcpListener) -> Self {
        Self {
            wire: listener.accept().await.unwrap().0,
            decoder: Decoder::new(),
            frames: VecDeque::new(),
            speaking: false,
            live: false,
        }
    }

    /// The frame types received up to and including the first `kind`.
    async fn until(&mut self, kind: &str) -> Vec<String> {
        let mut seen = Vec::new();
        loop {
            let next = self.next().await;
            if next != "describe" {
                seen.push(next.clone());
            }
            if next == kind {
                return seen;
            }
        }
    }

    async fn next(&mut self) -> String {
        loop {
            if let Some(frame) = self.frames.pop_front() {
                let kind = frame.header.r#type;
                match kind.as_str() {
                    "describe" => self.send("info", json!({})).await,
                    "audio-start" => (self.speaking, self.live) = (true, true),
                    "hassmic-flush" => self.live = false,
                    "hassmic-end" | "audio-stop" if self.live => (self.speaking, self.live) = (false, false),
                    "pause-satellite" => (self.speaking, self.live) = (false, false),
                    _ => (),
                }
                return kind;
            }
            let mut bytes = [0; 4096];
            let n = self.wire.read(&mut bytes).await.unwrap();
            assert_ne!(n, 0, "missing satellite frame");
            self.frames.extend(self.decoder.feed(&bytes[..n]).unwrap());
        }
    }

    async fn send(&mut self, kind: &str, data: Value) {
        let frame = Frame {
            header: Header {
                r#type: kind.into(),
                data: None,
                data_length: 0,
                payload_length: 0,
            },
            data: Some(data),
            payload: vec![],
        };
        self.wire.write_all(&encode(&frame)).await.unwrap();
    }

    async fn wake(&mut self) {
        assert!(!self.speaking, "hassmic is still speaking: the wake starts no run");
        let data = json!({"start_stage":"asr","end_stage":"tts","restart_on_end":false,"wake_word_name":"Fixture"});
        self.send("run-pipeline", data).await;
    }
}
