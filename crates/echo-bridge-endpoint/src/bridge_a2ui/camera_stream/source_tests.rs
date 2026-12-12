//! The real source's Port OS signalling with a fake Port OS: the route's
//! streams become the upstream offer's m-lines, the offer goes out single
//! peer, and a session Port OS may have started is ended when the open is
//! dropped. The upstream peer is real (host candidates only, no STUN).
use super::{
    portos::{self, Portos},
    source::{PortosSource, Source},
};
use echo_agent_api::{ToolError, ToolResult};
use echo_media::{Fanout, Line, Media};
use echo_screen_server::{StreamError, StreamFuture};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const DOOR: &str = "me/ep/AAAAAAAAAAAAAAAAAAAAAA";
const INITIATE: &str = "rtc-session/initiate-session-with-offer";
const STUN: &str = "stun:stun.e2e.test:3478"; // lint-rules: allow-literal synthetic ICE server, never contacted
const TURN: &str = "turn:turn.e2e.test"; // lint-rules: allow-literal synthetic ICE server, never contacted
const OTHER: &str = "stun:other.e2e.test"; // lint-rules: allow-literal synthetic ICE server, never contacted

fn texts(documents: &[Value], is_error: bool) -> ToolResult {
    let blocks: Vec<Value> = documents
        .iter()
        .map(|document| json!({"type":"text","text":document.to_string()}))
        .collect();
    ToolResult {
        content: Value::Array(blocks),
        is_error,
    }
}

fn routed(configuration: &Value) -> ToolResult {
    texts(
        &[json!({"results":[{"routes":[{"interfaces":[{"name":"rtc-session","configuration":configuration}]}]}]})],
        false,
    )
}

/// Answers the route; refuses or never answers the offer.
struct Fake {
    calls: Mutex<Vec<(String, Value)>>,
    hang: bool,
    /// Notified once a never-answered offer is outstanding.
    offered: tokio::sync::Notify,
}

impl Portos for Fake {
    fn call<'a>(&'a self, name: &'a str, args: Value) -> StreamFuture<'a, Result<ToolResult, ToolError>> {
        Box::pin(async move {
            self.calls.lock().unwrap().push((name.to_owned(), args.clone()));
            if name == portos::QUERY {
                let streams = json!([{"id":"v","mediaKind":"VIDEO","direction":"SENDONLY"},
                    {"id":"a","mediaKind":"AUDIO","direction":"RECVONLY"}]);
                return Ok(routed(&json!({ "supportedStreams": streams })));
            }
            if args["message"] == INITIATE {
                if self.hang {
                    self.offered.notify_one();
                    std::future::pending::<()>().await;
                }
                return Ok(texts(&[json!({"message":format!("Camera {DOOR} is offline")})], true));
            }
            Ok(texts(&[], false))
        })
    }
}

fn fake(hang: bool) -> Arc<Fake> {
    Arc::new(Fake {
        calls: Mutex::default(),
        hang,
        offered: tokio::sync::Notify::new(),
    })
}

#[tokio::test]
async fn the_offer_follows_the_route_s_streams_and_goes_out_single_peer() {
    let portos = fake(false);
    let source = PortosSource::new(portos.clone());
    let refused = source.start(DOOR, Fanout::default().feed()).await.err();
    assert_eq!(refused, Some(StreamError::Refused("Camera <id> is offline".into())));
    let calls = portos.calls.lock().unwrap().clone();
    let names: Vec<_> = calls.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [portos::QUERY, portos::CONTROL],
        "a refused offer started nothing to end"
    );
    let offer = &calls[1].1;
    let sdp = offer["payload"]["offer"]["value"].as_str().unwrap().to_owned();
    let mut payload = offer.clone();
    for volatile in ["/payload/sessionId", "/payload/offer/value", "/idempotencyKey"] {
        *payload.pointer_mut(volatile).unwrap() = json!("-");
    }
    assert_eq!(
        payload,
        json!({"id":DOOR,"message":INITIATE,"waitForResult":true,"idempotencyKey":"-","payload":{
            "sessionId":"-","sessionDomain":"camera","sessionDuration":300,"autoAnswer":false,
            "offer":{"format":"SDP","value":"-"}}})
    );
    let video = sdp.find("m=video").unwrap();
    let audio = sdp.find("m=audio").unwrap();
    assert!(video < audio, "the route's order");
    assert!(sdp[video..audio].contains("a=recvonly") && sdp[audio..].contains("a=inactive"));
}

#[tokio::test]
async fn a_dropped_offer_ends_the_session_port_os_may_have_started() {
    let portos = fake(true);
    let source = PortosSource::new(portos.clone());
    // The open is dropped while Port OS has not answered the offer it was sent.
    let mut open = Box::pin(source.start(DOOR, Fanout::default().feed()));
    tokio::select! {
        _ = &mut open => unreachable!("an unanswered offer opened"),
        () = portos.offered.notified() => (),
    }
    drop(open);
    for _ in 0..100 {
        if portos.calls.lock().unwrap().len() == 3 {
            break;
        }
        tokio::task::yield_now().await;
    }
    let calls = portos.calls.lock().unwrap().clone();
    let session = &calls[1].1["payload"]["sessionId"];
    let end = &calls[2].1;
    assert_eq!(
        (end["message"].as_str(), &end["payload"]["sessionId"]),
        (Some("rtc-session/disconnect-session"), session)
    );
}

#[test]
fn the_route_gives_stun_urls_and_the_streams_to_receive() {
    let configuration = json!({
        "iceServers":[{"urls":[STUN, TURN]},{"urls":OTHER}],
        "supportedStreams":[{"id":"v","mediaKind":"VIDEO","direction":"SENDONLY"},
            {"id":"a","mediaKind":"AUDIO","direction":"SENDRECV"},{"id":"d","mediaKind":"DATA"}]
    });
    let route = portos::route(&routed(&configuration)).unwrap();
    assert_eq!(route.stun, [STUN, OTHER]);
    let receive = |media| Line { media, receive: true };
    assert_eq!(route.lines, [receive(Media::Video), receive(Media::Audio)]);
    let bare = portos::route(&routed(&json!({}))).unwrap();
    assert_eq!((bare.stun.len(), bare.lines), (0, vec![receive(Media::Video)]));
    assert!(portos::route(&texts(&[json!({"results":[]})], false)).is_none());
}

#[test]
fn the_answer_is_the_camera_s_sdp_or_port_os_s_words_without_ids() {
    let answered = json!({"results":[{"message":{"body":{"answer":{"value":{"sdp":"v=0 synthetic"}}}}}]});
    assert_eq!(portos::answer(&texts(&[answered], false)), Ok("v=0 synthetic".into()));
    let refused = json!({"results":[{"error":{"message":"No route to me/ep/AAAAAAAAAAAAAAAAAAAAAA now"}}]});
    assert_eq!(
        portos::answer(&texts(&[refused], false)),
        Err("No route to <id> now".into())
    );
}
