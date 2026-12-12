//! A Port OS text start: the run has no device microphone and no device run.
//! T1 on memory ports, and T3 on the real Wyoming wire to a fake hassmic on
//! 127.0.0.1. The same Wyoming peer also witnesses wake-run playback holds.
use super::*;
use crate::bridge_endpoint::remote_start;
use crate::bridge_voice::retained_link::{Capture, Handle, Retained};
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
    let (result, settlement) = work.await;
    assert!(settlement.is_none());
    let stats = result.unwrap();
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
    let (mut link, mut satellite) = registered(&retained, &listener).await;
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
    let ((result, settlement), wire) = tokio::join!(work, script);
    assert!(settlement.is_none());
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

#[tokio::test(start_paused = true)]
async fn t3_loop_hold_keeps_an_open_wyoming_reply_past_its_original_timeout() {
    crate::bridge_runtime::bridge_clock::drive(Box::pin(held_wyoming_reply())).await;
}

async fn held_wyoming_reply() {
    use crate::bridge_world::{SessionPort, connector, scope};

    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let (connector, world) = connector(listener.local_addr().unwrap().into(), false).unwrap();
    let retained = Retained::new(connector);
    let (mut link, mut satellite) = registered(&retained, &listener).await;
    let mut events = link.events().unwrap();
    assert!(matches!(events.recv().await.unwrap(), Some(LinkEvent::Other)));
    satellite.wake().await;
    let mic = microphone(&mut events).await;

    let (mut port, tx) = port();
    let options = Options {
        session_max: Duration::from_secs(12),
        ..guard(Some(Duration::from_secs(15)))
    };
    let opened = Instant::now();
    let session = scope(world.clone(), None, async {
        SessionPort::on_connected_call(
            opened,
            options.listen_timeout,
            options.session_max,
            options.response_deadline,
        )
    })
    .await
    .unwrap();
    let token = session.token().clone();
    let (played, mut played_rx) = mpsc::channel(1);
    send(&tx, [turn(true)]).await;
    let work = scope(
        world.clone(),
        None,
        run_opened(
            &link,
            &mut events,
            mic,
            &mut port,
            (options, opened, Some(session)),
            std::future::pending(),
            |notice| {
                if matches!(notice, Notice::ReplyPlayed) {
                    played.try_send(()).unwrap();
                }
                Ok(())
            },
        ),
    );
    let script = settle_held_playback(&mut satellite, &world, (&token, opened), &tx, &mut played_rx);
    let (stats, ()) = tokio::try_join!(work, script).unwrap();
    assert_eq!((stats.reply_received, stats.reply_sent), (0, 0));
    assert_eq!(opened.elapsed(), Duration::from_secs(108));
    assert!(played_rx.try_recv().is_err());
    assert_eq!(world.loop_session(&token), None);
}

async fn settle_held_playback(
    satellite: &mut Satellite,
    world: &crate::bridge_world::Controller,
    (token, opened): (&Arc<()>, Instant),
    tx: &mpsc::Sender<Result<MediaEvent, Error>>,
    played: &mut mpsc::Receiver<()>,
) -> Result<(), Error> {
    assert_eq!(satellite.until("audio-start").await, ["audio-start"]);
    assert_eq!(satellite.until("hassmic-thinking").await, ["hassmic-thinking"]);
    let handle = world.loop_session(token).unwrap();
    advance_loop_hold(world, handle, opened).await;
    assert_eq!(world.loop_session(token), Some(handle));
    send(tx, [turn(false), said("The loop is ready."), done()]).await;
    satellite.acknowledge_playback().await;
    played.recv().await.ok_or(Error::Wyoming)?;
    assert_eq!(world.loop_session(token), Some(handle));
    assert!(world.set_loop_hold(handle, None));
    assert_eq!(satellite.until("hassmic-end").await, ["hassmic-end"]);
    Ok(())
}

async fn advance_loop_hold(
    world: &crate::bridge_world::Controller,
    session: echo_core_api::SessionHandle,
    opened: Instant,
) {
    assert!(world.set_loop_hold(session, Some(opened + Duration::from_secs(40))));
    tokio::time::advance(Duration::from_secs(30)).await;
    assert!(world.set_loop_hold(session, Some(opened + Duration::from_secs(120))));
    // Cross both the original 77 s Play budget and the first hold's 105 s
    // budget while the same delegated turn is still pending.
    tokio::time::advance(Duration::from_secs(78)).await;
}

async fn registered<C: LinkConnector>(retained: &Retained<C>, listener: &TcpListener) -> (Handle<C::Link>, Satellite) {
    tokio::join!(
        async {
            let link = retained.connect().await.unwrap();
            link.enable_capture(30).await.unwrap();
            link
        },
        async {
            let mut satellite = Satellite::accept(listener).await;
            satellite.until("run-satellite").await;
            satellite.send("info", json!({})).await;
            satellite
        },
    )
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
    async fn acknowledge_playback(&mut self) {
        assert_eq!(self.until("audio-stop").await, ["audio-stop"]);
        self.send("played", json!({})).await;
    }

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
