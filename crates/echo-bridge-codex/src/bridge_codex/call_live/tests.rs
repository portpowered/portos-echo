//! T1: a Live API call's turns, ends and refusals, read from its own server
//! events on a paused clock.
use super::*;
use crate::bridge_codex::{
    Options,
    call_tests::{deadline, fixture, notification, options, read, write},
    fixture::{channel, voice},
};
use echo_config::{BridgeConfig, LiveProtocol, VisionConfig};
use echo_media::{AccessUnit, KeyframeWait, VideoChannel, VideoSent, VideoState};
use std::sync::Arc;

const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
const MS: Duration = Duration::from_millis(1);
const NONE: [&str; 0] = [];

fn delta(side: &str, text: &str) -> Value {
    json!({"type": format!("session.{side}_transcript.delta"), "event_id": "event-1", "delta": text,
        "start_ms": 0, "end_ms": 20})
}

fn relayed(role: &str, text: &str, done: bool) -> Event {
    Event::Transcript {
        role: role.into(),
        text: text.into(),
        done,
    }
}

/// The events as `user+words`, `user=whole`, `reply+words`, `reply=whole`.
fn told(events: VecDeque<Event>) -> Vec<String> {
    events
        .into_iter()
        .map(|event| match event {
            Event::Transcript { role, text, done } => {
                let who = if role == "assistant" { "reply" } else { "user" };
                format!("{who}{}{text}", if done { '=' } else { '+' })
            }
            Event::ReplyDone { text } => format!("reply={text}"),
            Event::Closed => "closed".into(),
            _ => "other".into(),
        })
        .collect()
}

/// The user's words go on as they come; a pause ends their turn with the
/// whole of it, and no speech start is made up.
#[test]
fn a_pause_ends_the_users_turn_with_its_whole_transcript() {
    let (mut live, now) = (Live::default(), Instant::now());
    assert_eq!(told(live.server_event(&delta("input", "What"), now)), ["user+What"]);
    let last = now + 900 * MS;
    assert_eq!(
        told(live.server_event(&delta("input", " time?"), last)),
        ["user+ time?"]
    );
    assert_eq!(live.due(), Some(last + USER_PAUSE));
    assert_eq!(told(live.release_due(last + USER_PAUSE - MS)), NONE);
    // A turn whose end is due ends before the next one's first word.
    let next = live.server_event(&delta("input", "Wait"), last + USER_PAUSE);
    assert_eq!(told(next), ["user=What time?", "user+Wait"]);
}

/// The reply ends once its words and its sound are both quiet: the sound may
/// run on after the words, be over before them, or never come.
#[test]
fn a_reply_ends_when_its_words_and_its_sound_are_quiet() {
    let now = Instant::now();
    let opened = || {
        let mut live = Live::default();
        assert_eq!(told(live.server_event(&delta("output", "Noon."), now)), ["reply+Noon."]);
        live
    };
    let mut spoken = opened();
    assert_eq!(spoken.due(), Some(now + SOUND_WAIT));
    spoken.sounded(now + 3_000 * MS);
    assert_eq!(spoken.due(), Some(now + 3_000 * MS + REPLY_QUIET));
    assert_eq!(
        told(spoken.release_due(now + 3_000 * MS + REPLY_QUIET)),
        ["reply=Noon."]
    );
    assert_eq!(spoken.due(), None);
    // A cut reply ends before the next one's first word.
    let mut cut = opened();
    cut.cut();
    assert_eq!(
        told(cut.server_event(&delta("output", "Okay."), now)),
        ["reply=Noon.", "reply+Okay."]
    );
    assert_eq!(told(cut.server_event(&delta("output", " Bye."), now)), ["reply+ Bye."]);
    // Sound alone opens no reply.
    spoken.sounded(now + 9_000 * MS);
    assert_eq!(spoken.due(), None);
    // The last reply's sound is not this one's; a sound just before the words is.
    let mut early = Live::default();
    early.sounded(now - REPLY_QUIET - MS);
    let _ = early.server_event(&delta("output", "Noon."), now);
    assert_eq!(early.due(), Some(now + SOUND_WAIT));
    early.sounded(now - 100 * MS);
    assert_eq!(early.due(), Some(now + REPLY_QUIET));
    // A downlink that never goes quiet holds the end only so long.
    let mut noisy = opened();
    noisy.sounded(now + MAX_HOLD);
    assert_eq!(noisy.due(), Some(now + MAX_HOLD));
}

/// Codex relays the same words: the first source to bring one is the call's,
/// and the sideband takes over when the channel ends.
#[test]
fn one_source_brings_the_words_and_the_sideband_takes_over() {
    let now = Instant::now();
    let mut live = Live::default();
    let _ = live.server_event(&delta("input", "Hi"), now);
    assert_eq!(told(live.control(relayed("user", "Hi", false), now)), NONE);
    assert_eq!(told(live.control(relayed("user", "Hi", true), now)), NONE);
    assert_eq!(
        told(live.control(Event::ReplyDone { text: "Hello".into() }, now)),
        NONE,
        "the reader ends the reply itself"
    );
    assert_eq!(told(live.control(Event::Other, now)), ["other"]);
    live.channel_ended();
    assert_eq!(
        told(live.control(relayed("assistant", "Hello", false), now)),
        ["reply+Hello"]
    );
    let mut sideband = Live::default();
    let _ = sideband.control(relayed("user", "Hi", false), now);
    assert_eq!(told(sideband.server_event(&delta("input", "Hi"), now)), NONE);
}

/// The session's end ends the call behind the turns it cut off, unless Codex
/// asked for it; an error event ends it only for quota. Traces hold names.
#[test]
fn the_sessions_end_and_a_quota_refusal_end_the_call() {
    let now = Instant::now();
    let closed = |reason: &str| json!({"type": "session.closed", "reason": reason, "usage": {}});
    let mut live = Live::default();
    let _ = live.server_event(&delta("output", "It is"), now);
    assert_eq!(told(live.server_event(&closed("close_requested"), now)), NONE);
    assert_eq!(
        told(live.server_event(&closed("expired"), now)),
        ["reply=It is", "closed"]
    );
    assert_eq!(told(live.server_event(&closed("Some new text"), now)), ["closed"]);
    let error = |code: Value, message: &str| json!({"type": "error", "error": {"type": "invalid_request_error", "code": code, "message": message}});
    assert_eq!(
        told(live.server_event(&error(Value::Null, "SYNTHETIC_VALUE"), now)),
        NONE
    );
    assert!(!live.quota);
    let refused = error(json!("insufficient_quota"), "SYNTHETIC_VALUE");
    assert_eq!(told(live.server_event(&refused, now)), ["closed"]);
    assert!(live.quota);
    assert_eq!(
        json!(live.notes),
        json!([
            ["call.live_closed", {"reason": "expired"}],
            ["call.live_closed", {"reason": "other"}],
            ["call.live_error", {"code": "other", "type": "invalid_request_error"}],
            ["call.live_error", {"code": "insufficient_quota", "type": "invalid_request_error"}],
        ])
    );
}

fn config(protocol: &str) -> BridgeConfig {
    let mode = format!("mode = \"api_key\"\nprotocol = \"{protocol}\"");
    BridgeConfig::from_toml_str(&EXAMPLE.replace("mode = \"chatgpt\"", &mode)).unwrap()
}

/// How a call on `protocol` ends when its start is `refused`, or, once it is
/// connected, when its channel brings `event`.
async fn ended(protocol: &str, refused: Option<&str>, event: Value) -> Error {
    let config = config(protocol);
    let (mut io, mut server) = fixture();
    let (mut peer, _frames) = voice(None);
    let (events, feed) = channel();
    peer.events = Some(events);
    let client = async {
        let mut call = MediaCall::new(&mut io, peer);
        let options = Options {
            connections: Some(&config),
            ..options()
        };
        call.start(&options, vec![], deadline()).await?;
        feed.send(event.to_string()).unwrap();
        call.next().await.map(|_| ())
    };
    let remote = async {
        // The config's connections are read before the thread starts.
        let mut request = read(&mut server).await;
        while request["method"] != "thread/start" {
            write(&mut server, json!({"id": request["id"], "result": {}})).await;
            request = read(&mut server).await;
        }
        let thread = json!({"id": request["id"], "result": {"thread": {"id": "thread-1"}}});
        write(&mut server, thread).await;
        let start = read(&mut server).await;
        write(&mut server, json!({"id": start["id"], "result": {}})).await;
        let (method, params) = match refused {
            Some(message) => (
                "thread/realtime/error",
                json!({"threadId": "thread-1", "message": message}),
            ),
            None => (
                "thread/realtime/sdp",
                json!({"threadId": "thread-1", "sdp": "fixture-answer"}),
            ),
        };
        notification(&mut server, method, params).await;
        server
    };
    tokio::join!(client, remote).0.unwrap_err()
}

/// A refusal for quota is the call's error, at its start and in its session;
/// any other failure, and any other protocol, fails as before.
#[tokio::test(start_paused = true)]
async fn a_quota_refusal_is_the_calls_own_error() {
    let quota = Some("SYNTHETIC_VALUE insufficient_quota");
    assert_eq!(ended("live_api", quota, Value::Null).await, QUOTA);
    assert_eq!(ended("live", quota, Value::Null).await, Error::Unavailable);
    assert_eq!(
        ended("live_api", Some("SYNTHETIC_VALUE"), Value::Null).await,
        Error::Unavailable
    );
    let event = json!({"type": "error", "error": {"type": "billing_not_active", "code": null}});
    assert_eq!(ended("live_api", None, event).await, QUOTA);
}

/// A video track in one state, which takes nothing.
struct Track(VideoState);

impl VideoChannel for Track {
    fn state(&self) -> VideoState {
        self.0
    }
    fn send_unit(&self, _: AccessUnit) -> Result<VideoSent, echo_media::Error> {
        Err(echo_media::Error::NotConnected)
    }
    fn stop(&self) {}
    fn keyframe_wanted(&self) -> KeyframeWait {
        Box::pin(std::future::pending())
    }
}

/// A held text start's stale peer is replaced before it connects: the camera
/// starts on the new peer's track, once that one is accepted.
#[tokio::test(start_paused = true)]
async fn the_camera_view_follows_the_call_to_a_renewed_peer() {
    let (own, camera) = crate::bridge_camera::own_tests::own_camera(None);
    camera.offer_video();
    let vision = VisionConfig {
        stream: true,
        ..VisionConfig::default()
    };
    let own = own.with_vision(&vision, true);
    let streams = || camera.video_requests.lock().unwrap().len();
    let (mut io, _server) = fixture();
    let (mut peer, _frames) = voice(None);
    peer.video = Some(Arc::new(Track(VideoState::Offered)));
    crate::bridge_vision::speech_scope(async {
        let mut call = MediaCall::new(&mut io, peer);
        call.call.protocol = LiveProtocol::LiveApi;
        call.realtime.live = Some(Live::default());
        crate::bridge_vision::run(true);
        let view = call.start_vision(Some(&own), None).await.unwrap();
        tokio::time::sleep(5_000 * MS).await;
        assert_eq!(streams(), 0);
        call.peer.video = Some(Arc::new(Track(VideoState::Accepted)));
        call.realtime.rewire(call.camera_media());
        tokio::time::sleep(5_000 * MS).await;
        assert_eq!(streams(), 1);
        view.finish().await;
    })
    .await;
}
