//! Controlled Codex generation for the configured call recovery journeys.
use echo_codex::{
    codex_io::{LocalFuture, LocalProgress, LocalTransport},
    codex_protocol::{Message, decode_value},
    codex_rpc::RpcError,
    codex_supervisor::{LocalGeneration, LocalHome, LocalLauncher, SupervisorConfig},
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::Notify;

#[derive(Clone, Copy)]
pub(super) enum Reply {
    Tool,
    Transcript,
}

pub(super) struct Peer {
    reply: Reply,
    pub started: AtomicUsize,
    pub joined: AtomicUsize,
    pub calls: AtomicUsize,
    pub disconnected: Notify,
    pub results: Mutex<Vec<Value>>,
}

impl Peer {
    pub fn new(reply: Reply) -> Arc<Self> {
        Arc::new(Self {
            reply,
            started: AtomicUsize::new(0),
            joined: AtomicUsize::new(0),
            calls: AtomicUsize::new(0),
            disconnected: Notify::new(),
            results: Mutex::default(),
        })
    }
}

pub(super) struct Launcher(pub Arc<Peer>);

impl LocalLauncher for Launcher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        let number = self.0.started.fetch_add(1, Ordering::SeqCst);
        assert_eq!(number, self.0.joined.load(Ordering::SeqCst));
        Box::new(Generation {
            peer: self.0.clone(),
            _home: home,
        })
    }
}

struct Generation {
    peer: Arc<Peer>,
    _home: LocalHome,
}

impl LocalGeneration for Generation {
    fn ready(&mut self) -> LocalFuture<'_, Box<dyn LocalTransport>> {
        Box::pin(async { Ok(Box::new(Transport(self.peer.clone(), VecDeque::new())) as Box<dyn LocalTransport>) })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            tokio::task::yield_now().await;
            self.peer.joined.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

struct Transport(Arc<Peer>, VecDeque<Message>);

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                self.receive(request)?;
                Ok(LocalProgress::Sent)
            } else if let Some(message) = self.1.pop_front() {
                Ok(LocalProgress::Received(message))
            } else {
                self.0.disconnected.notified().await;
                Err(RpcError::Disconnected)
            }
        })
    }
}

impl Transport {
    fn receive(&mut self, request: &Value) -> Result<(), RpcError> {
        let id = &request["id"];
        let result = match request["method"].as_str() {
            Some("account/read") => {
                assert_eq!(request["params"], json!({"refreshToken":false}));
                json!({"account":{"type":"chatgpt","planType":"synthetic"},"requiresOpenaiAuth":true})
            }
            // Each call renders its connections before `thread/start`.
            Some("config/batchWrite" | "config/mcpServer/reload") => json!({}),
            // With ChatGPT sign-in it also reads the installed connectors.
            Some("app/installed") => json!({"apps": []}),
            Some("thread/start") => json!({"thread":{"id":"fixture-thread"}}),
            Some("thread/realtime/start") => {
                assert_eq!(
                    request["params"]["transport"],
                    json!({"type":"webrtc","sdp":"fixture-offer"})
                );
                assert_eq!(request["params"]["version"], "v3");
                let call = self.0.calls.fetch_add(1, Ordering::SeqCst) + 1;
                self.push(json!({"method":"thread/realtime/sdp","params":{
                    "threadId":"fixture-thread","sdp":"fixture-answer"
                }}))?;
                self.push(json!({"id":id,"result":{}}))?;
                return self.call_events(call);
            }
            Some("thread/realtime/stop") => {
                self.push(json!({"method":"thread/realtime/closed","params":{"threadId":"fixture-thread"}}))?;
                json!({})
            }
            None => {
                assert_eq!(id, "fixture-tool");
                self.0.results.lock().unwrap().push(request["result"].clone());
                return Ok(());
            }
            _ => return Err(RpcError::Malformed),
        };
        self.push(json!({"id":id,"result":result}))
    }

    fn call_events(&mut self, call: usize) -> Result<(), RpcError> {
        match self.0.reply {
            Reply::Transcript => self.push(json!({"method":"thread/realtime/transcript/done","params":{
                "threadId":"fixture-thread","role":"assistant","text":"fixture reply"
            }})),
            Reply::Tool => {
                self.push(json!({"method":"turn/started","params":{
                    "threadId":"fixture-thread","turn":{"id":"fixture-turn"}
                }}))?;
                self.push(json!({"id":"fixture-tool","method":"item/tool/call","params":{
                    "threadId":"fixture-thread","turnId":"fixture-turn","callId":format!("fixture-call-{call}"),
                    "tool":"test_echo","arguments":{"text":"delegated echo"},"namespace":null
                }}))
            }
        }
    }

    fn push(&mut self, message: Value) -> Result<(), RpcError> {
        self.1.push_back(decode_value(message)?);
        Ok(())
    }
}
