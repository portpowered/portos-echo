//! The fake's VM side: the Noise WebSocket that the link registers on, prompts
//! through and reports to.
use std::{collections::HashMap, io, sync::Arc};

use futures_util::{SinkExt as _, StreamExt as _};
use ring::rand::{SecureRandom as _, SystemRandom};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
    time::Instant,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request as WsRequest, Response as WsResponse},
        http::StatusCode,
    },
};
use x25519_dalek::StaticSecret;

use super::{Command, Observed, PROGRESS, Prompt, VM_ID, invalid, stopped};
use crate::{
    control,
    noise::{Session, responder::Responder},
    wire::{Assembler, Body, Frame, Packetizer, Request, Response, decode_request, encode_response},
};

pub(super) async fn serve_vm(
    listener: TcpListener,
    tls: TlsAcceptor,
    token: String,
    observe: Arc<watch::Sender<Observed>>,
    mut commands: mpsc::Receiver<Command>,
) {
    while let Ok((socket, _)) = listener.accept().await {
        if let Ok(peer) = Peer::accept(&tls, socket, &token).await {
            let _ = peer.run(&observe, &mut commands).await;
        }
    }
}

type Socket = WebSocketStream<TlsStream<TcpStream>>;

struct Peer {
    socket: Socket,
    noise: Session,
    assembler: Assembler,
    packetizer: Packetizer,
    decoder: control::Decoder,
    control: Option<i64>,
    pending: HashMap<i64, Request>,
    sessions: HashMap<String, String>,
    invokes: HashMap<String, oneshot::Sender<Value>>,
    count: u64,
}

impl Peer {
    async fn accept(tls: &TlsAcceptor, socket: TcpStream, token: &str) -> io::Result<Self> {
        let socket = tls.accept(socket).await?;
        let bearer = format!("Bearer {token}");
        let target = format!("/v1/noise?vm_id={VM_ID}");
        #[allow(clippy::result_large_err, reason = "tungstenite's handshake callback type")]
        let check = |request: &WsRequest, response: WsResponse| -> Result<WsResponse, ErrorResponse> {
            let path = request
                .uri()
                .path_and_query()
                .map(tokio_tungstenite::tungstenite::http::uri::PathAndQuery::as_str);
            let authorization = request
                .headers()
                .get("authorization")
                .map(tokio_tungstenite::tungstenite::http::HeaderValue::as_bytes);
            if path == Some(target.as_str()) && authorization == Some(bearer.as_bytes()) {
                return Ok(response);
            }
            let mut refusal = ErrorResponse::new(None);
            *refusal.status_mut() = StatusCode::UNAUTHORIZED;
            Err(refusal)
        };
        let mut socket = accept_hdr_async(socket, check).await.map_err(io::Error::other)?;
        let mut keys = [0; 64];
        SystemRandom::new().fill(&mut keys).map_err(|_| invalid())?;
        let (static_key, ephemeral) = keys.split_at(32);
        let static_key = StaticSecret::from(<[u8; 32]>::try_from(static_key).map_err(|_| invalid())?);
        let ephemeral = StaticSecret::from(<[u8; 32]>::try_from(ephemeral).map_err(|_| invalid())?);
        let first = binary(&mut socket).await?;
        let (handshake, _, second) =
            Responder::reply(&static_key, ephemeral, &[], &first, &[]).map_err(|_| invalid())?;
        socket.send(Message::binary(second)).await.map_err(io::Error::other)?;
        let third = binary(&mut socket).await?;
        let (_, noise) = handshake.finish(&third).map_err(|_| invalid())?;
        Ok(Self {
            socket,
            noise,
            assembler: Assembler::default(),
            packetizer: Packetizer::default(),
            decoder: control::Decoder::default(),
            control: None,
            pending: HashMap::new(),
            sessions: HashMap::new(),
            invokes: HashMap::new(),
            count: 0,
        })
    }

    async fn run(
        mut self,
        observe: &watch::Sender<Observed>,
        commands: &mut mpsc::Receiver<Command>,
    ) -> io::Result<()> {
        loop {
            tokio::select! {
                frame = self.next_frame() => self.frame(frame?, observe).await?,
                Some(command) = commands.recv() => self.command(command).await?,
            }
        }
    }

    async fn frame(&mut self, frame: Frame, observe: &watch::Sender<Observed>) -> io::Result<()> {
        let id = frame.id;
        match frame.body {
            Body::Request(request) if request.path == "/link-control" => {
                self.control = Some(id);
                self.respond(id, 200, Vec::new(), false).await
            }
            Body::Request(request) if request.end_body => self.complete(id, request, observe).await,
            Body::Request(request) => {
                self.pending.insert(id, request);
                Ok(())
            }
            Body::Chunk { data, .. } if self.control == Some(id) => self.control_data(&data, observe).await,
            Body::Chunk { data, end_body } => {
                let Some(mut request) = self.pending.remove(&id) else {
                    return Ok(());
                };
                request.body.extend(data);
                if end_body {
                    return self.complete(id, request, observe).await;
                }
                self.pending.insert(id, request);
                Ok(())
            }
            Body::Reset { .. } | Body::Response(_) => {
                self.pending.remove(&id);
                Ok(())
            }
        }
    }

    async fn control_data(&mut self, mut data: &[u8], observe: &watch::Sender<Observed>) -> io::Result<()> {
        while let Some(message) = self.decoder.next(&mut data).map_err(|_| invalid())? {
            if message["method"] == "link.register" {
                observe.send_modify(|observed| observed.registrations.push(message.clone()));
                self.send_control(&json!({"type": "res", "id": message["id"], "ok": true}))
                    .await?;
            } else if message["method"] == "link.result" {
                observe.send_modify(|observed| observed.results.push(message.clone()));
                if let Some(reply) = message["id"].as_str().and_then(|id| self.invokes.remove(id)) {
                    let _ = reply.send(message);
                }
            }
        }
        Ok(())
    }

    async fn complete(&mut self, id: i64, request: Request, observe: &watch::Sender<Observed>) -> io::Result<()> {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
        let session = body["session_id"].as_str().unwrap_or_default().to_owned();
        match request.path.as_str() {
            "/chat/stream" => {
                self.count += 1;
                let user = format!("user-{}", self.count);
                self.sessions.insert(session.clone(), user.clone());
                let message = body["message"].as_str().unwrap_or_default().to_owned();
                let prompt = Prompt {
                    session_id: session.clone(),
                    task_id: task_id(&message),
                    message,
                };
                observe.send_modify(|observed| observed.prompts.push(prompt));
                let ack = json!({"result": {"session_id": session, "is_thread": true, "message_id": user}});
                self.respond(id, 200, ack.to_string().into_bytes(), true).await
            }
            "/chat/subscribe" => self.subscribe(id, &session).await,
            path => {
                observe.send_modify(|observed| observed.other.push(path.to_owned()));
                Ok(())
            }
        }
    }

    async fn subscribe(&mut self, id: i64, session: &str) -> io::Result<()> {
        self.respond(id, 200, Vec::new(), false).await?;
        let Some(user) = self.sessions.get(session).cloned() else {
            return Ok(());
        };
        let reply = format!("reply-{user}");
        let events = [
            (
                "delta.message_start",
                json!({"message_id": reply, "reply_to_message_id": user}),
            ),
            ("delta.text_append", json!({"message_id": reply, "text": PROGRESS})),
            (
                "delta.message_done",
                json!({"message_id": reply, "display_text": PROGRESS}),
            ),
        ];
        for (seq, (name, mut payload)) in (1_u64..).zip(events) {
            payload["session_id"] = json!(session);
            let mut data = json!({"type": "event", "seq": seq, "event": name, "payload": payload})
                .to_string()
                .into_bytes();
            data.push(b'\n');
            self.send(&Frame {
                id,
                body: Body::Chunk { data, end_body: false },
            })
            .await?;
        }
        Ok(())
    }

    async fn command(&mut self, command: Command) -> io::Result<()> {
        match command {
            Command::Report { params, reply } => {
                self.count += 1;
                let call = format!("report-{}", self.count);
                let invoke = json!({
                    "id": call, "method": "link.invoke", "command": "echo.report.result",
                    "timeout_ms": 10000, "params": params,
                });
                self.invokes.insert(call, reply);
                self.send_control(&invoke).await
            }
            Command::Unpair => {
                self.send_control(&json!({"type": "event", "event": "link.unpaired"}))
                    .await
            }
        }
    }

    async fn send_control(&mut self, value: &Value) -> io::Result<()> {
        let id = self.control.ok_or_else(invalid)?;
        let data = control::encode(value).map_err(|_| invalid())?;
        self.send(&Frame {
            id,
            body: Body::Chunk { data, end_body: false },
        })
        .await
    }

    async fn respond(&mut self, id: i64, status: i32, body: Vec<u8>, end_body: bool) -> io::Result<()> {
        let response = Response {
            status,
            body,
            end_body,
            ..Response::default()
        };
        self.send(&Frame {
            id,
            body: Body::Response(response),
        })
        .await
    }

    async fn send(&mut self, frame: &Frame) -> io::Result<()> {
        for part in self.packetizer.split(&encode_response(frame)).map_err(|_| invalid())? {
            let packet = self.noise.send.encrypt(&part, &[]).map_err(|_| invalid())?;
            self.socket
                .send(Message::binary(packet))
                .await
                .map_err(io::Error::other)?;
        }
        Ok(())
    }

    async fn next_frame(&mut self) -> io::Result<Frame> {
        loop {
            let packet = binary(&mut self.socket).await?;
            let chunk = self.noise.receive.decrypt(packet, &[]).map_err(|_| invalid())?;
            if let Some(bytes) = self.assembler.push(&chunk, Instant::now()).map_err(|_| invalid())? {
                return decode_request(&bytes).map_err(|_| invalid());
            }
        }
    }
}

async fn binary(socket: &mut Socket) -> io::Result<Vec<u8>> {
    loop {
        match socket.next().await {
            Some(Ok(Message::Binary(bytes))) => return Ok(bytes.to_vec()),
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            _ => return Err(stopped()),
        }
    }
}

fn task_id(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("Task ID: ")?;
    let (id, _) = rest.split_once('\n')?;
    Some(id.to_owned())
}
