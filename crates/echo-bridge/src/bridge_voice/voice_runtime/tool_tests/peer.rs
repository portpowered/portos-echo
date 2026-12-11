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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scenario {
    Echo,
    Approval,
    Idle,
    Reply,
    StoredVoice,
    MuseReplacement,
    UnlinkedReply,
    Trace,
    EarlyTool,
    TraceApproval,
    Isolation,
    Exit(&'static str),
}

impl Scenario {
    fn traced_tools(self) -> bool {
        matches!(
            self,
            Self::Trace | Self::EarlyTool | Self::TraceApproval | Self::Isolation
        )
    }
}

pub(super) struct Peer {
    pub scenario: Scenario,
    pub started: AtomicUsize,
    pub joined: AtomicUsize,
    pub requests: Mutex<Vec<Value>>,
    pub results: Mutex<Vec<Value>>,
    pub release_exit: Notify,
}

impl Peer {
    pub fn new(scenario: Scenario) -> Self {
        Self {
            scenario,
            started: AtomicUsize::new(0),
            joined: AtomicUsize::new(0),
            requests: Mutex::default(),
            results: Mutex::default(),
            release_exit: Notify::new(),
        }
    }

    pub fn parameters(&self, method: &str) -> Value {
        let requests = self.requests.lock().unwrap();
        let mut matches = requests.iter().filter(|request| request["method"] == method);
        let params = matches.next().expect("observed Codex request")["params"].clone();
        assert!(matches.next().is_none(), "unexpected duplicate {method}");
        params
    }
}

pub(super) struct Launcher(pub Arc<Peer>);

impl LocalLauncher for Launcher {
    fn launch(&self, _: &SupervisorConfig, home: LocalHome) -> Box<dyn LocalGeneration> {
        let started = self.0.started.fetch_add(1, Ordering::SeqCst);
        assert_eq!(started, self.0.joined.load(Ordering::SeqCst));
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
        Box::pin(async {
            Ok(Box::new(Transport {
                peer: self.peer.clone(),
                incoming: VecDeque::new(),
                turn: "fixture-turn",
                held_exit: None,
            }) as Box<dyn LocalTransport>)
        })
    }

    fn shutdown(&mut self) -> LocalFuture<'_, ()> {
        Box::pin(async {
            tokio::task::yield_now().await;
            self.peer.joined.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

struct Transport {
    peer: Arc<Peer>,
    incoming: VecDeque<Message>,
    turn: &'static str,
    held_exit: Option<&'static str>,
}

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(async move {
            if let Some(request) = outgoing {
                self.receive(request)?;
                return Ok(LocalProgress::Sent);
            }
            if let Some(cause) = self.held_exit
                && self.incoming.is_empty()
            {
                self.peer.release_exit.notified().await;
                self.held_exit = None;
                self.exit_events(cause)?;
            }
            match self.incoming.pop_front() {
                Some(message) => Ok(LocalProgress::Received(message)),
                None => std::future::pending().await,
            }
        })
    }
}

impl Transport {
    fn receive(&mut self, request: &Value) -> Result<(), RpcError> {
        let Some(method) = request["method"].as_str() else {
            return self.tool_result(request);
        };
        self.peer.requests.lock().unwrap().push(request.clone());
        let params = &request["params"];
        let result = match method {
            "account/read" => {
                assert_eq!(params, &json!({"refreshToken":false}));
                json!({"account":{"type":"chatgpt","planType":"synthetic"},"requiresOpenaiAuth":true})
            }
            "thread/start" => self.thread(params),
            "thread/realtime/start" => return self.realtime(request),
            "thread/realtime/stop" => {
                self.event("thread/realtime/closed", &json!({"threadId":"fixture-thread"}))?;
                json!({})
            }
            "turn/interrupt" => {
                assert_eq!(self.peer.scenario, Scenario::Exit("timeout"));
                assert_eq!(params, &json!({"threadId":"fixture-thread","turnId":"fixture-turn"}));
                self.response(request, &json!({}))?;
                for status in ["interrupted", "completed", "interrupted"] {
                    self.complete_turn(self.turn, status)?;
                }
                return Ok(());
            }
            // Synthetic account voices; Settings reads them and writes a pick.
            "account/voiceSettings/read" => {
                assert_eq!(params, &Value::Null);
                json!({"selected":"cove","voices":[{"voice":"cove","name":"Cove"},{"voice":"maple","name":"Maple"}]})
            }
            // Each call also renders its connections before `thread/start`.
            "account/voiceSettings/write" | "config/batchWrite" | "config/mcpServer/reload" => json!({}),
            // With ChatGPT sign-in it also reads the installed connectors.
            "app/installed" => json!({"apps": []}),
            _ => return Err(RpcError::Malformed),
        };
        self.response(request, &result)
    }

    fn thread(&self, params: &Value) -> Value {
        let mut expected = Vec::new();
        let scenario = self.peer.scenario;
        if !matches!(
            scenario,
            Scenario::UnlinkedReply | Scenario::MuseReplacement | Scenario::StoredVoice
        ) {
            expected.extend(["test_echo", "test_wait", "test_requires_approval", "ui_show_emotion"]);
        }
        // Every scenario serves the screen, so the runner is also offered faces.
        expected.extend([
            "extend_session",
            "end_session",
            "show_emotion",
            "list_emotes",
            "get_emote",
            "save_emote",
            "remove_emote",
            "play_audio",
            "stop_audio",
            "upload_file",
        ]);
        if scenario == Scenario::MuseReplacement && self.peer.started.load(Ordering::SeqCst) == 1 {
            expected.push("ask_muse");
        }
        let names: Vec<_> = params["dynamicTools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        // A config with a home also offers the six connection tools, last.
        let connections = crate::bridge_connections::tools::NAMES;
        if names.ends_with(&connections) {
            expected.extend(connections);
        }
        assert_eq!(names, expected);
        json!({"thread":{"id":"fixture-thread"}})
    }

    fn realtime(&mut self, request: &Value) -> Result<(), RpcError> {
        let params = &request["params"];
        assert_eq!(params["version"], "v3");
        assert_eq!(params["transport"], json!({"type":"webrtc","sdp":"fixture-offer"}));
        self.event(
            "thread/realtime/sdp",
            &json!({"threadId":"fixture-thread","sdp":"fixture-answer"}),
        )?;
        self.response(request, &json!({}))?;
        let scenario = self.peer.scenario;
        if matches!(
            scenario,
            Scenario::Reply | Scenario::UnlinkedReply | Scenario::MuseReplacement | Scenario::StoredVoice
        ) {
            return self.event(
                "thread/realtime/transcript/done",
                &json!({"threadId":"fixture-thread","role":"assistant","text":"fixture reply"}),
            );
        }
        if scenario.traced_tools() || matches!(scenario, Scenario::Exit(_)) {
            self.handoff("delegation-7", "handoff-7", "synthetic-query-7")?;
        }
        if scenario == Scenario::EarlyTool {
            self.tool_request(false)?;
        }
        self.start_turn()?;
        if let Scenario::Exit(cause) = scenario {
            self.held_exit = Some(cause);
            return Ok(());
        }
        if scenario.traced_tools() {
            self.search()?;
        }
        if scenario != Scenario::EarlyTool {
            self.tool_request(matches!(scenario, Scenario::Approval | Scenario::TraceApproval))?;
        }
        Ok(())
    }

    fn exit_events(&mut self, cause: &str) -> Result<(), RpcError> {
        match cause {
            "disconnected" => return Err(RpcError::Disconnected),
            "shutdown" | "kill" | "media" => return Ok(()),
            "timeout" => return self.tool_request(true),
            "error" | "closed" => {
                return self.event(
                    if cause == "error" {
                        "thread/realtime/error"
                    } else {
                        "thread/realtime/closed"
                    },
                    &json!({"threadId":"fixture-thread","message":"synthetic-private-error"}),
                );
            }
            _ => {}
        }
        let turn = if cause == "malformed" { "" } else { self.turn };
        let status = if cause == "failed" { "failed" } else { "completed" };
        self.complete_turn(turn, status)?;
        self.complete_turn(turn, status)?;
        self.answer("late-answer", "late-not-an-answer")
    }

    fn tool_result(&mut self, request: &Value) -> Result<(), RpcError> {
        assert_eq!(request["id"], "fixture-tool");
        let scenario = self.peer.scenario;
        let result = &request["result"];
        if scenario.traced_tools() {
            let (tool, arguments) = tool(scenario == Scenario::TraceApproval);
            self.item(
                "item/completed",
                &json!({"type":"dynamicToolCall","id":"fixture-call","tool":tool,
                    "arguments":arguments,"status":"completed","contentItems":result["contentItems"],
                    "success":result["success"]}),
            )?;
            self.answer("answer-7", "synthetic-result-7")?;
            self.complete_turn(self.turn, "completed")?;
            self.complete_turn(self.turn, "completed")?;
        }
        self.peer.results.lock().unwrap().push(result.clone());
        if scenario == Scenario::Isolation && self.turn == "fixture-turn" {
            self.second_turn()?;
        }
        Ok(())
    }

    fn second_turn(&mut self) -> Result<(), RpcError> {
        self.turn = "fixture-turn-2";
        self.handoff("delegation-8", "handoff-8", "second task")?;
        self.start_turn()?;
        for (thread, turn) in [
            ("foreign-thread", self.turn),
            ("fixture-thread", "unknown-turn"),
            ("fixture-thread", "fixture-turn"),
        ] {
            self.event(
                "item/completed",
                &json!({"threadId":thread,"turnId":turn,"item":{
                    "type":"mcpToolCall","id":"foreign-item","tool":"foreign_tool","server":"foreign-server",
                    "status":"completed","result":{"content":[]}
                }}),
            )?;
        }
        self.complete_turn("fixture-turn", "completed")?;
        self.tool_request(false)
    }

    fn tool_request(&mut self, approval: bool) -> Result<(), RpcError> {
        let (tool, arguments) = tool(approval);
        self.push(json!({"id":"fixture-tool","method":"item/tool/call","params":{
            "threadId":"fixture-thread","turnId":self.turn,"callId":"fixture-call",
            "tool":tool,"arguments":arguments,"namespace":null
        }}))
    }

    fn search(&mut self) -> Result<(), RpcError> {
        let mut item = json!({"type":"webSearch","id":"search-7","query":"synthetic-query-7",
            "action":{"type":"search","query":"synthetic-query-7","queries":null}});
        self.item("item/started", &item)?;
        item["results"] = json!([{"url":"http://127.0.0.1/synthetic-source","text":"synthetic-result-7",
            "account_id":"synthetic-account","authorization":"synthetic-auth"}]);
        self.item("item/completed", &item)
    }

    fn handoff(&mut self, id: &str, item: &str, transcript: &str) -> Result<(), RpcError> {
        self.event(
            "thread/realtime/itemAdded",
            &json!({"threadId":"fixture-thread","item":{
                "type":"handoff_request","handoff_id":id,"item_id":item,"input_transcript":transcript,"active_transcript":[]
            }}),
        )
    }

    fn start_turn(&mut self) -> Result<(), RpcError> {
        self.event(
            "turn/started",
            &json!({"threadId":"fixture-thread","turn":{"id":self.turn}}),
        )
    }

    fn complete_turn(&mut self, turn: &str, status: &str) -> Result<(), RpcError> {
        self.event(
            "turn/completed",
            &json!({"threadId":"fixture-thread","turn":{"id":turn,"status":status}}),
        )
    }

    fn answer(&mut self, id: &str, text: &str) -> Result<(), RpcError> {
        self.item(
            "item/completed",
            &json!({"type":"agentMessage","id":id,"phase":"final_answer","text":text}),
        )
    }

    fn item(&mut self, method: &str, item: &Value) -> Result<(), RpcError> {
        self.event(
            method,
            &json!({"threadId":"fixture-thread","turnId":self.turn,"item":item}),
        )
    }

    fn event(&mut self, method: &str, params: &Value) -> Result<(), RpcError> {
        self.push(json!({"method":method,"params":params}))
    }

    fn response(&mut self, request: &Value, result: &Value) -> Result<(), RpcError> {
        self.push(json!({"id":request["id"],"result":result}))
    }

    fn push(&mut self, message: Value) -> Result<(), RpcError> {
        self.incoming.push_back(decode_value(message)?);
        Ok(())
    }
}

fn tool(approval: bool) -> (&'static str, Value) {
    if approval {
        ("test_requires_approval", json!({}))
    } else {
        ("test_echo", json!({"text":"delegated echo"}))
    }
}
