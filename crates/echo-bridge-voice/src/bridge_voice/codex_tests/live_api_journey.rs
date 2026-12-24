//! T3: one Live API conversation over a fake app server and a fake Live peer,
//! on a paused clock. The peer's data channel sends only what the API
//! documents: transcript deltas, a bare hand-off and the session's end. The
//! device hears the agent's result, one barge cuts one reply, and the session's
//! end ends the call.
use super::*;
use crate::{
    bridge_codex::{
        Options,
        fixture::{channel, voice},
    },
    bridge_voice::{Notice, SessionNotice, SessionOptions, conversation, quiescence::pending as pump},
};
use echo_bridge_world::bridge_pacing::BARGE_QUIET;
use echo_link::{
    EchoLink, LinkConnector, LinkEvent, LinkEvents, MicFrame,
    fake::{Command, FakeConnector, Observer},
};
use std::{cell::RefCell, time::Duration};

/// The level of a frame of the reply's audio, and of one after it.
const SPEECH: i16 = 1200;
const SILENCE: i16 = 0;
const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");

fn session() -> SessionOptions {
    SessionOptions {
        listen_timeout: Some(Duration::from_secs(60)),
        session_max: Duration::from_secs(600),
        idle: Duration::from_secs(5),
        response_timeout: Duration::from_secs(30),
        played_timeout: Duration::from_secs(1),
        standalone_world: crate::bridge_world::Controller::for_voice_fixture,
        reply_lead_ms: 200,
        muted: false,
    }
}

/// The peer's side of the data channel and its reply audio.
struct Peer {
    events: mpsc::UnboundedSender<String>,
    audio: mpsc::Sender<PcmFrame>,
}

impl Peer {
    fn event(&self, event: &Value) {
        self.events.send(event.to_string()).unwrap();
    }

    fn said(&self, side: &str, delta: &str) {
        self.event(
            &json!({"type": format!("session.{side}_transcript.delta"), "event_id": "event-1",
            "delta": delta, "start_ms": 0, "end_ms": 20}),
        );
    }
}

/// Accept the call's start: the thread, then the public Live API route.
async fn accept(server: &mut Server) {
    let mut request = read(server).await;
    while request["method"] != "thread/realtime/start" {
        let result = if request["method"] == "thread/start" {
            json!({"thread": {"id": "thread-1"}})
        } else {
            json!({})
        };
        write(server, json!({"id": request["id"], "result": result})).await;
        request = read(server).await;
    }
    assert_eq!(request["params"]["model"], "gpt-live-1.2");
    assert_eq!(request["params"]["liveApi"]["audio"]["output"]["voice"], "marin");
    let answer = json!({"threadId": "thread-1", "sdp": "fixture-answer"});
    notification(server, "thread/realtime/sdp", answer).await;
    write(server, json!({"id": request["id"], "result": {}})).await;
}

fn cuts(observer: &Observer) -> usize {
    let commands = observer.commands();
    commands.iter().filter(|c| matches!(c, Command::Cut(_))).count()
}

fn heard(observer: &Observer) -> usize {
    let commands = observer.commands();
    commands.iter().filter(|c| matches!(c, Command::Frame(_))).count()
}

/// What the run told the bridge that this journey follows.
fn told(notice: &SessionNotice, notices: &RefCell<Vec<&'static str>>) {
    let name = match notice {
        SessionNotice::Started => "started",
        SessionNotice::ReplyCompleted(_) => "reply",
        SessionNotice::Run(Notice::ReplyStarted) => "speaking",
        _ => return,
    };
    notices.borrow_mut().push(name);
}

/// The example configuration on an API key, which names no protocol.
fn on_a_key() -> echo_config::BridgeConfig {
    let mode = "mode = \"api_key\"";
    let config = echo_config::BridgeConfig::from_toml_str(&EXAMPLE.replace("mode = \"chatgpt\"", mode)).unwrap();
    assert_eq!(config.live.protocol, echo_config::LiveProtocol::LiveApi);
    config
}

#[tokio::test(start_paused = true)]
async fn t3_a_live_api_call_hears_delegates_speaks_yields_and_ends() {
    let config = on_a_key();
    let (mut io, mut server) = fixture();
    let (mut media, audio) = voice(None);
    let (events, sender) = channel();
    media.events = Some(events);
    let peer = Peer { events: sender, audio };
    let observer = Observer::default();
    let mut link = FakeConnector::new(observer.clone()).connect().await.unwrap();
    let mut device = link.events().unwrap();
    let wake = MicFrame {
        format: crate::bridge_audio::format(16_000),
        payload: vec![0; 640].into(),
    };
    observer.wake("Computer", vec![wake]);
    let Some(LinkEvent::Wake(run)) = device.recv().await.unwrap() else {
        unreachable!("the device wakes first")
    };
    let notices = RefCell::new(Vec::new());
    let mut work = Box::pin(async {
        let mut call = MediaCall::new(&mut io, media);
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        call.start(&options, vec![], deadline()).await.unwrap();
        let ended = std::future::pending();
        conversation((&link, &mut device, run), &mut call, session(), ended, |notice| {
            told(&notice, &notices);
            Ok(())
        })
        .await
    });
    tokio::select! {
        result = &mut work => unreachable!("the call is open: {result:?}"),
        () = accept(&mut server) => {}
    }
    hand_off(&mut server, &peer, &observer, work.as_mut()).await;
    talk_over(&peer, &observer, work.as_mut()).await;
    // Each reply starts once and ends once, the cut one too.
    let told = ["started", "speaking", "reply", "speaking", "reply", "speaking", "reply"];
    assert_eq!(*notices.borrow(), told);
    // The session's own end ends the call as a failure does.
    peer.event(&json!({"type": "session.closed", "reason": "expired", "usage": {}}));
    assert_eq!(work.await, Err(Error::Unavailable));
}

/// The call handles what came, then `ms` pass.
async fn after<F: Future<Output: std::fmt::Debug>>(ms: u64, mut work: std::pin::Pin<&mut F>) {
    pump(work.as_mut()).await;
    tokio::time::advance(Duration::from_millis(ms)).await;
}

/// The user asks; the hand-off carries no words, and the agent's result is spoken.
async fn hand_off<F: Future<Output: std::fmt::Debug>>(
    server: &mut Server,
    peer: &Peer,
    observer: &Observer,
    mut work: std::pin::Pin<&mut F>,
) {
    peer.event(&json!({"type": "session.started"}));
    peer.said("input", "Turn on");
    peer.said("input", " the lamp.");
    after(1_000, work.as_mut()).await;
    let delegation = json!({"id": "handoff-1", "type": "client", "target": null});
    peer.event(&json!({"type": "session.delegation.created", "offset_ms": 900, "delegation": delegation}));
    let item = json!({"type": "handoff_request", "handoff_id": "handoff-1"});
    let added = json!({"threadId": "thread-1", "item": item});
    notification(server, "thread/realtime/itemAdded", added).await;
    turn(server, "turn/started", "turn-1").await;
    after(3_000, work.as_mut()).await;
    turn(server, "turn/completed", "turn-1").await;
    pump(work.as_mut()).await;
    assert_eq!(heard(observer), 0);

    // Codex relays the words the channel brought, which are not doubled.
    speak(peer, "The lamp is on.", work.as_mut()).await;
    let relayed = json!({"threadId": "thread-1", "role": "assistant", "delta": "The lamp is on."});
    notification(server, "thread/realtime/transcript/delta", relayed).await;
    pump(work.as_mut()).await;
    settle(peer, observer, work.as_mut()).await;
    assert!(heard(observer) >= 4 && cuts(observer) == 0);
}

/// A later turn talks over its answer: one cut, however many words it has.
async fn talk_over<F: Future<Output: std::fmt::Debug>>(
    peer: &Peer,
    observer: &Observer,
    mut work: std::pin::Pin<&mut F>,
) {
    peer.said("input", "Which lamp?");
    after(1_000, work.as_mut()).await;
    pump(work.as_mut()).await;
    // Words over a reply cut it only once it sounds from the device.
    peer.said("output", "The one in the");
    ticks(25, peer, SPEECH, work.as_mut()).await;
    for word in ["No,", " the", " kitchen."] {
        pump(work.as_mut()).await;
        peer.said("input", word);
    }
    ticks(BARGE_QUIET.as_millis() / 20, peer, SILENCE, work.as_mut()).await;
    assert_eq!(cuts(observer), 1);
    observer.finish(Ok(()));
    pump(work.as_mut()).await;
    speak(peer, "The kitchen one is on.", work.as_mut()).await;
    settle(peer, observer, work.as_mut()).await;
    assert_eq!(cuts(observer), 1);
}

/// Her words, then their audio.
async fn speak<F: Future<Output: std::fmt::Debug>>(peer: &Peer, words: &str, mut work: std::pin::Pin<&mut F>) {
    peer.said("output", words);
    // The first words after a cut drop the audio queued before them.
    pump(work.as_mut()).await;
    ticks(4, peer, SPEECH, work).await;
}

/// Frame times pass, each with one frame from `peer`. GPT-Live never pauses its
/// RTP: silent frames follow the speech, as measured on the Echo.
async fn ticks<F: Future<Output: std::fmt::Debug>>(
    count: u128,
    peer: &Peer,
    level: i16,
    mut work: std::pin::Pin<&mut F>,
) {
    for _ in 0..count {
        peer.audio.try_send([level; 320]).unwrap();
        after(20, work.as_mut()).await;
        pump(work.as_mut()).await;
    }
}

/// The reply's words and sound stay quiet until its end, and the device plays it out.
async fn settle<F: Future<Output: std::fmt::Debug>>(peer: &Peer, observer: &Observer, mut work: std::pin::Pin<&mut F>) {
    ticks(50, peer, SILENCE, work.as_mut()).await;
    observer.finish(Ok(()));
    pump(work.as_mut()).await;
}
