//! T3: real Wyoming mute ordering with a loopback peer and a paused clock.
use super::*;
use crate::bridge_voice::retained_link::{Capture, Retained};
use echo_contracts::wyoming::{Decoder, Event as Frame, Header, encode};
use echo_wyoming::{ClientOptions, adapter::connector};
use std::{collections::VecDeque, net::Ipv4Addr};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[derive(Debug, PartialEq, Eq)]
enum Receipt {
    Played,
    Opened,
    Mute(bool),
}

#[tokio::test(start_paused = true)]
async fn t3_wake_loop_listen_releases_wyoming_run_before_later_capture() {
    crate::bridge_mcp::bridge_clock::drive(Box::pin(retired_wyoming_run())).await;
}

async fn retired_wyoming_run() {
    let stops = cron::with_loop_fixture(async |_, timers, voice, session, inbox| {
        let token = session.token().clone();
        let first = arm(&timers, &token, 5).await;
        let second = arm(&timers, &token, 8).await;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let retained = Retained::new(connector(listener.local_addr().unwrap(), ClientOptions::default()));
        let (link, accepted) = tokio::join!(retained.connect(), listener.accept());
        let mut link = link.unwrap();
        let mut peer = Peer(accepted.unwrap().0, Decoder::new(), VecDeque::new());
        link.enable_capture(30).await.unwrap();
        peer.expect("run-satellite").await;
        peer.send("info", json!({}), vec![]).await;
        let mut events = link.events().unwrap();
        let seen = Seen::default();
        let (input, media) = mpsc::channel(4);
        let (receipts, mut observed) = mpsc::channel(4);
        let mut port = TestVoice {
            inbox,
            media,
            seen: &seen,
            stop: None,
        };
        let start = admit_text(WakeOrigin::Portos, false)
            .await
            .with_loop_listen(Some(WINDOW));
        let work = start.scope(crate::bridge_voice::run_opened(
            &link,
            &mut events,
            Capture::Silent,
            &mut port,
            (options(None), Instant::now(), Some(session)),
            pending(),
            |notice| {
                let receipt = match notice {
                    Notice::Device(LinkEvent::Played) => Receipt::Played,
                    Notice::LoopMicOpened => Receipt::Opened,
                    Notice::Device(LinkEvent::Mute(muted)) => Receipt::Mute(muted),
                    _ => return Ok(()),
                };
                receipts.try_send(receipt).unwrap();
                Ok(())
            },
        ));
        let alarm = Alarm {
            timers,
            voice,
            token,
            first,
            second,
        };
        let script = async {
            exercise(&mut peer, &input, &mut observed, &seen, &alarm).await;
            Ok(())
        };
        let (stats, ()) = tokio::try_join!(biased; Box::pin(work), script).unwrap();
        assert_eq!(
            (stats.received_chunks, stats.microphone_chunks, stats.microphone_frames),
            (2, 2, 2)
        );
        let delivered = seen.delivered.borrow();
        assert_eq!(delivered.len(), 2);
        assert!(delivered[0].starts_with("[Loop w_1 "));
        assert!(delivered[1].starts_with("[Loop w_2 "));
    })
    .await;
    assert_eq!(
        stops,
        [("w_1".into(), "delegate".into()), ("w_2".into(), "delegate".into())]
    );
}

struct Alarm {
    timers: cron::Timers,
    voice: Voice,
    token: Arc<()>,
    first: String,
    second: String,
}

async fn exercise(
    peer: &mut Peer,
    input: &mpsc::Sender<MediaEvent>,
    observed: &mut mpsc::Receiver<Receipt>,
    seen: &Seen,
    alarm: &Alarm,
) {
    peer.reply(input, observed).await;
    advance(Duration::from_secs(5)).await;
    cron::poll_loop_fixture(&alarm.timers, &alarm.voice);
    peer.reply(input, observed).await;
    peer.open().await;
    assert_eq!(observed.recv().await, Some(Receipt::Opened));
    peer.pcm().await;
    wait_for_uplink(seen, &seen.audible, 1).await;

    let silence = seen.silence.get();
    retire(&alarm.timers, &alarm.token, &alarm.first).await;
    // Paced silence proves the bridge has retired capture before mute can end the wire run.
    tokio::task::yield_now().await;
    advance(Duration::from_millis(1)).await;
    wait_for_uplink(seen, &seen.silence, silence + 1).await;
    peer.send("hassmic-mute", json!({"muted":true}), vec![]).await;
    assert_eq!(observed.recv().await, Some(Receipt::Mute(true)));
    peer.pcm().await;
    peer.send("hassmic-mute", json!({"muted":false}), vec![]).await;
    assert_eq!(observed.recv().await, Some(Receipt::Mute(false)));
    assert_eq!(seen.audible.get(), 1);

    advance(WINDOW - Duration::from_millis(1)).await;
    cron::poll_loop_fixture(&alarm.timers, &alarm.voice);
    peer.reply(input, observed).await;
    peer.open().await;
    assert_eq!(observed.recv().await, Some(Receipt::Opened));
    peer.pcm().await;
    wait_for_uplink(seen, &seen.audible, 2).await;
    retire(&alarm.timers, &alarm.token, &alarm.second).await;
    peer.expect("hassmic-end").await;
}

async fn wait_for_uplink(seen: &Seen, counter: &Cell<usize>, expected: usize) {
    while counter.get() < expected {
        seen.uplink_ready.notified().await;
    }
    assert_eq!(counter.get(), expected);
}

struct Peer(TcpStream, Decoder, VecDeque<Frame>);

impl Peer {
    async fn reply(&mut self, input: &mpsc::Sender<MediaEvent>, observed: &mut mpsc::Receiver<Receipt>) {
        self.expect("audio-start").await;
        input
            .send(MediaEvent::control(Event::ReplyDone {
                text: "fixture reply".into(),
            }))
            .await
            .unwrap();
        self.expect("audio-stop").await;
        self.send("played", json!({}), vec![]).await;
        assert_eq!(observed.recv().await, Some(Receipt::Played));
    }

    async fn open(&mut self) {
        let data = self.expect("hassmic-start-run").await;
        let id = data["requestId"].as_str().unwrap();
        self.send(
            "run-pipeline",
            json!({
                "requestId":id,"start_stage":"asr","end_stage":"tts",
                "restart_on_end":false,"wake_word_name":""
            }),
            vec![],
        )
        .await;
    }

    async fn pcm(&mut self) {
        self.send(
            "audio-chunk",
            json!({"rate":16000,"width":2,"channels":1}),
            spoken_frame().payload.to_vec(),
        )
        .await;
    }

    async fn expect(&mut self, kind: &str) -> serde_json::Value {
        loop {
            if let Some(frame) = self.2.pop_front() {
                match frame.header.r#type.as_str() {
                    "hassmic-thinking" => continue,
                    "describe" => {
                        self.send("info", json!({}), vec![]).await;
                        continue;
                    }
                    actual => assert_eq!(actual, kind),
                }
                return frame.data.unwrap_or_default();
            }
            let mut bytes = [0; 4096];
            let n = self.0.read(&mut bytes).await.unwrap();
            assert_ne!(n, 0, "missing satellite frame {kind}");
            self.2.extend(self.1.feed(&bytes[..n]).unwrap());
        }
    }

    async fn send(&mut self, kind: &str, data: serde_json::Value, payload: Vec<u8>) {
        let frame = Frame {
            header: Header {
                r#type: kind.into(),
                data: None,
                data_length: 0,
                payload_length: 0,
            },
            data: Some(data),
            payload,
        };
        self.0.write_all(&encode(&frame)).await.unwrap();
    }
}
