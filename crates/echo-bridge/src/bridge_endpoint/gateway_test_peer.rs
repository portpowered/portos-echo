//! The endpoint T3 device gateway, as the live gateway README describes it:
//! any upgrade with a Bearer is accepted, and a token without the auth-link
//! claim (or no longer current) is closed at once with 4403. The device's text
//! `ping` is answered with `pong`, and every command frame sent to the device
//! opens its `header.id` for one correlated reply, unless the test says no
//! caller waits for it. Port OS opens a command only for an interface the
//! route declared (`EndpointState::open_command`); a frame for any other is
//! still delivered, so the bridge's own checks run, but opens nothing.
use echo_mcp_auth::mock::{Mock, State};
use futures_util::{SinkExt, StreamExt};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{
    net::TcpListener,
    sync::{Notify, mpsc},
    task::JoinHandle,
    time::Instant,
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Callback, ErrorResponse, Request, Response},
        http::{Response as HttpResponse, StatusCode},
        protocol::{CloseFrame, frame::coding::CloseCode},
    },
};

pub(super) const PATH: &str = "/devices/loopback%20link%2F%25";

pub(super) struct Gateway {
    pub(super) template: String,
    pub(super) received: mpsc::Receiver<GatewayEvent>,
    pub(super) frames: mpsc::Sender<Message>,
    /// When each keepalive `ping` arrived.
    pub(super) pings: Pings,
    disconnect: Arc<Notify>,
    failures: Arc<AtomicUsize>,
    unwaited: Unwaited,
    issuer: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}

pub(super) type Pings = Arc<Mutex<Vec<Instant>>>;
/// Command ids no caller waits for: their frames open no reply.
type Unwaited = Arc<Mutex<std::collections::BTreeSet<String>>>;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum GatewayEvent {
    Upgrade(String, String, bool),
    /// Closed with 4403: the Bearer had no auth-link claim or was not current.
    Forbidden(String),
    Disconnected,
    Rejected(Instant),
}

type Seen = Arc<Mutex<Option<(String, String, bool)>>>;

impl Gateway {
    pub(super) async fn open(mock: &Mock) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let template = format!(
            "ws://127.0.0.1:{}/devices/{{authLinkId}}", // lint-rules: allow-literal port interpolated from the loopback listener
            listener.local_addr().unwrap().port()
        );
        let (events, received) = mpsc::channel(8);
        let (frames, outgoing) = mpsc::channel(8);
        let failures = Arc::new(AtomicUsize::new(0));
        let pings = Pings::default();
        let disconnect = Arc::new(Notify::new());
        let unwaited = Unwaited::default();
        let peer = Peer {
            events,
            disconnect: disconnect.clone(),
            failures: failures.clone(),
            issuer: mock.state.clone(),
            pings: pings.clone(),
            unwaited: unwaited.clone(),
        };
        let task = tokio::spawn(peer.serve(listener, outgoing));
        Self {
            template,
            received,
            frames,
            pings,
            disconnect,
            failures,
            unwaited,
            issuer: mock.state.clone(),
            task,
        }
    }

    /// Wait until the bridge's route declaration is in, as a caller sees the
    /// route before it sends a command.
    pub(super) async fn declared(&self) {
        let declared = || {
            let state = self.issuer.lock().unwrap();
            state
                .endpoint
                .declared_routes
                .values()
                .any(|interfaces| !interfaces.is_empty())
        };
        while !declared() {
            tokio::task::yield_now().await;
        }
    }

    /// No caller waits for command `id`: a fire-and-forget request, or one
    /// past Port OS's 60 s. Its reply is answered 404.
    pub(super) fn unwaited(&self, id: &str) {
        self.unwaited.lock().unwrap().insert(id.into());
    }

    /// The next upgrade was admitted with this access token.
    pub(super) async fn assert_upgrade(&mut self, token: &str) {
        let wanted = GatewayEvent::Upgrade(PATH.into(), format!("Bearer {token}"), false);
        assert_eq!(self.received.recv().await, Some(wanted));
    }

    pub(super) async fn assert_disconnect(&mut self) {
        assert_eq!(self.received.recv().await, Some(GatewayEvent::Disconnected));
    }

    pub(super) fn reject_next(&self, count: usize) {
        self.failures.store(count, Ordering::SeqCst);
    }

    /// End the connection's hour: close 4000 (CYCLE).
    pub(super) async fn cycle(&self) {
        self.close(4000).await;
    }

    /// Close the live connection with a gateway close code.
    pub(super) async fn close(&self, code: u16) {
        let close = CloseFrame {
            code: CloseCode::from(code),
            reason: "synthetic".into(),
        };
        self.frames.send(Message::Close(Some(close))).await.unwrap();
    }

    /// Drop the live TCP connection without sending a WebSocket close frame.
    pub(super) fn drop_connection(&self) {
        self.disconnect.notify_one();
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Peer {
    events: mpsc::Sender<GatewayEvent>,
    disconnect: Arc<Notify>,
    failures: Arc<AtomicUsize>,
    issuer: Arc<Mutex<State>>,
    pings: Pings,
    unwaited: Unwaited,
}

impl Peer {
    async fn serve(self, listener: TcpListener, mut frames: mpsc::Receiver<Message>) {
        while let Ok((stream, _)) = listener.accept().await {
            let seen = Seen::default();
            let upgrade = Upgrade(&self.events, &self.failures, seen.clone());
            let Ok(mut socket) = accept_hdr_async(stream, upgrade).await else {
                continue;
            };
            let Some((path, bearer, proof)) = seen.lock().unwrap().take() else {
                continue;
            };
            let token = bearer.strip_prefix("Bearer ").unwrap_or_default();
            if !self.issuer.lock().unwrap().admits_gateway(token) {
                let close = CloseFrame {
                    code: CloseCode::from(4403),
                    reason: "forbidden".into(),
                };
                let _ = socket.send(Message::Close(Some(close))).await;
                self.events.send(GatewayEvent::Forbidden(bearer)).await.unwrap();
                continue;
            }
            self.events
                .send(GatewayEvent::Upgrade(path, bearer, proof))
                .await
                .unwrap();
            self.connected(&mut socket, &mut frames).await;
            self.events.send(GatewayEvent::Disconnected).await.unwrap();
        }
    }
}

impl Peer {
    async fn connected<S>(
        &self,
        socket: &mut tokio_tungstenite::WebSocketStream<S>,
        frames: &mut mpsc::Receiver<Message>,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        loop {
            tokio::select! {
                () = self.disconnect.notified() => break,
                message = socket.next() => match message {
                    Some(Ok(Message::Text(text))) if text.as_str() == "ping" => {
                        self.pings.lock().unwrap().push(Instant::now());
                        if socket.send(Message::text("pong")).await.is_err() { break; }
                    }
                    Some(Ok(_)) => {}
                    _ => break,
                },
                Some(frame) = frames.recv() => {
                    self.open_request(&frame);
                    if socket.send(frame).await.is_err() { break; }
                }
            }
        }
    }

    /// Every command id a caller waits for may be answered once, when the
    /// route declared the command's interface.
    fn open_request(&self, frame: &Message) {
        let Message::Text(text) = frame else { return };
        let Ok(command) = serde_json::from_str::<serde_json::Value>(text.as_str()) else {
            return;
        };
        let awaited = command["header"]["id"]
            .as_str()
            .is_some_and(|id| !self.unwaited.lock().unwrap().contains(id));
        let _undeclared = self.issuer.lock().unwrap().endpoint.open_command(&command, awaited);
    }
}

struct Upgrade<'a>(&'a mpsc::Sender<GatewayEvent>, &'a AtomicUsize, Seen);

impl Callback for Upgrade<'_> {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        if self
            .1
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
            .is_ok()
        {
            self.0.try_send(GatewayEvent::Rejected(Instant::now())).unwrap();
            let mut refused = HttpResponse::new(None);
            *refused.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
            return Err(refused);
        }
        let bearer = request
            .headers()
            .get("Authorization")
            .and_then(|header| header.to_str().ok())
            .unwrap_or_default();
        *self.2.lock().unwrap() = Some((
            request.uri().path().into(),
            bearer.into(),
            request.headers().contains_key("DPoP"),
        ));
        Ok(response)
    }
}

/// Port OS refused exactly the one state report sent before it routed the
/// device (a delayed route); the refusal is taken so later checks see none.
pub(super) fn assert_refused_unrouted(mock: &Mock) {
    let refused = std::mem::take(&mut mock.state.lock().unwrap().endpoint.refusals);
    assert_eq!(refused, ["no route for the device yet"]);
}

/// The generic route messages the fake Port OS records, projected back to the
/// bridge's one report shape so the T3 witnesses read a single form.
pub(super) mod projection {
    use super::super::DEVICE;
    use serde_json::{Value, json};

    /// The bridge's report a generic route message carries, in the report's own
    /// shape (`requestId`, `sampledAtMs`, `speaker`, `assistant`, `expression`,
    /// `sessionEnded` and one reply), so witnesses read one form: the inverse of
    /// `wire::message`. A declaration carries none and projects to `{}`.
    pub(in crate::bridge_endpoint) fn projected(body: &Value) -> Value {
        let mut report = serde_json::Map::new();
        if let Some(token) = body["context"]["correlationToken"].as_str() {
            report.insert("requestId".into(), json!(token));
        }
        let payload = &body["payload"];
        let mut sampled = payload["timeOfSample"].as_str();
        let reply = match body["header"]["name"].as_str().unwrap_or_default() {
            "attribute-report" => {
                sampled = attributes(payload, &mut report);
                None
            }
            "session-ended" => Some(("sessionEnded", payload.clone())),
            "error-dispatch" => Some(("error", dispatched(&payload["error"]))),
            "get-snapshot-response" => {
                let image = &payload["image"];
                let snapshot = json!({"width":image["width"],"height":image["height"],"data":image["data"]});
                Some(("snapshot", snapshot))
            }
            "start-session-response" => Some(("startSession", payload.clone())),
            "end-session-response" => Some(("endSession", payload.clone())),
            "get-surface-response" => Some(("surface", payload.clone())),
            "get-components-response" => Some(("components", payload.clone())),
            _ => None,
        };
        if let Some((name, value)) = reply {
            report.insert(name.into(), value);
        }
        if let Some(ms) = sampled.and_then(epoch_ms) {
            report.insert("sampledAtMs".into(), json!(ms));
        }
        Value::Object(report)
    }

    /// An attribute report's speaker, assistant and expression claims; returns
    /// their sample time.
    fn attributes<'a>(payload: &'a Value, report: &mut serde_json::Map<String, Value>) -> Option<&'a str> {
        let (mut speaker, mut assistant) = (serde_json::Map::new(), serde_json::Map::new());
        let mut sampled = None;
        let attributes = payload["items"][0]["attributes"].as_array().into_iter().flatten();
        for attribute in attributes {
            let namespace = attribute["namespace"].as_str().unwrap_or_default();
            let interface = namespace
                .strip_prefix(echo_contracts::endpoint::CAPABILITY_PREFIX)
                .unwrap_or_default();
            let value = attribute["value"]["value"].clone();
            sampled = sampled.or_else(|| attribute["sampledAt"].as_str());
            let (claim, name, value) = match (interface, attribute["name"].as_str().unwrap_or_default()) {
                ("speaker", name @ ("volume" | "muted")) => (&mut speaker, name, value),
                ("assistant-session", "state") => (&mut assistant, "state", value),
                ("assistant-session", "session-id") => (&mut assistant, "sessionId", value),
                ("assistant-session", "origin") => (&mut assistant, "origin", value),
                ("facial-expression", "expression") => (&mut *report, "expression", json!({"value":value})),
                _ => continue,
            };
            claim.insert(name.into(), value);
        }
        for (name, claim) in [("speaker", speaker), ("assistant", assistant)] {
            if !claim.is_empty() {
                report.insert(name.into(), Value::Object(claim));
            }
        }
        sampled
    }

    /// A dispatch error as the bridge refused: its code, and the session id and
    /// origin of a `BUSY` or the field pointer its message names.
    fn dispatched(error: &Value) -> Value {
        let mut refused = json!({"code":error["code"]});
        let message = error["message"].as_str().unwrap_or_default();
        if let Some(session) = message.strip_prefix("sessionId=") {
            let (id, origin) = session.split_once(" origin=").unwrap_or((session, ""));
            refused["sessionId"] = json!(id);
            refused["origin"] = json!(origin);
        } else if message.starts_with('/') {
            refused["field"] = json!(message);
        }
        refused
    }

    /// Milliseconds since the epoch of an RFC 3339 UTC time with milliseconds,
    /// as `wire::rfc3339` writes it.
    fn epoch_ms(stamp: &str) -> Option<i64> {
        let number = |range: std::ops::Range<usize>| -> Option<i64> { stamp.get(range)?.parse().ok() };
        let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
        let seconds = (number(11..13)? * 60 + number(14..16)?) * 60 + number(17..19)?;
        // Days from the civil date (proleptic Gregorian), March-based years.
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let of_era = year - era * 400;
        let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
        Some((days * 86_400 + seconds) * 1000 + number(20..23)?)
    }

    #[test]
    fn a_generic_message_projects_back_to_the_bridge_report() {
        use echo_contracts::endpoint::{AssistantReport, AssistantState, Report, SpeakerReport, wire};
        let report = Report {
            sampled_at_ms: Some(951_825_600_125),
            speaker: Some(SpeakerReport {
                volume: 35,
                muted: true,
            }),
            assistant: Some(AssistantReport::new(AssistantState::Idle, None)),
            request_id: Some("volume".into()),
            ..Report::default()
        };
        let body = serde_json::to_value(wire::message(DEVICE, &report)).unwrap();
        assert_eq!(projected(&body), serde_json::to_value(&report).unwrap());
        let origin = echo_contracts::endpoint::SessionOrigin::Wake;
        let busy = Report::reply("busy", echo_contracts::endpoint::Reply::busy("s-1", origin));
        let body = serde_json::to_value(wire::message(DEVICE, &busy)).unwrap();
        assert_eq!(projected(&body), serde_json::to_value(&busy).unwrap());
    }
}
