//! T3: a `realtime` (v2) call through the pinned app server and patch 0005.
//! The pinned server creates the call on the Platform route and joins its
//! sideband; the fake scripts the user's turn as the Realtime API sends it,
//! with an image item another client added. Along the way:
//! - a Port OS text start goes on the call's own event channel as the user's
//!   item and a reply request;
//! - a wake's context on the live call reaches the sideband as a system item
//!   (the Realtime API refuses `developer` and the call would end);
//! - the `background_agent` call becomes a delegated turn that calls a saved
//!   MCP connection's tool and the bridge's own tool, and its answer, which
//!   holds both results, is spoken back;
//! - the reply's end waits for the server's `output_audio_buffer.stopped`,
//!   and the event channel's `speech_started` and `speech_stopped` reach the
//!   call's events; the sideband's relayed speech start is dropped, so the
//!   user's turn starts once.
use super::*;
use echo_codex::{
    DynamicTool,
    codex_protocol::{ToolContent, ToolResult},
};
use echo_config::{AgentTools, BridgeConfig, HomeConfig, LiveProtocol};
use std::sync::atomic::{AtomicBool, Ordering};

mod live_api;

const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
const REQUEST: &str = "Call realtime_probe with text vision and report the result.";
const REPLY: &str = "probe result: vision seen; connection: mcp seen";
const TEXT_START: &str = "Port OS asks what is on the screen.";
const SCREEN: &str = "the clock";

/// What the test tells the fake Realtime peer to do.
#[derive(Debug, PartialEq)]
enum Remote {
    /// The user's turn: speech start on the channel, the transcript (and a
    /// relayed speech start) on the sideband, speech end on the channel.
    Turn,
    /// The user's words and their hand-off, all on the sideband.
    Words,
    /// The reply's audio started and stopped.
    Spoken,
    End,
}

#[tokio::test]
async fn t3_pinned_realtime_call_delegates_and_speaks_past_image_items() {
    if run_isolated(
        module_path!(),
        "t3_pinned_realtime_call_delegates_and_speaks_past_image_items",
    )
    .await
    {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(journey()))
        .await
        .unwrap();
}

async fn journey() {
    let directory = tempfile::tempdir().unwrap();
    let config = pinned_config(directory.path());
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let bridge = bridge_config(directory.path(), spoof.url());
    let (mut provider, mut input, mut output, routes) = start().await;
    let (commands, receive) = mpsc::channel(2);
    let stopped = AtomicBool::new(false);
    let remote = remote(&mut input, &mut output, receive, &stopped);
    let client = client(&config, &bridge, &routes, commands, &stopped);
    let (seen, (mut remote, echoed, texts)) = tokio::join!(client, remote);
    remote.close();
    assert!((4..=8).contains(&echoed), "remote echoed {echoed} packets");
    check_text_start(&texts);
    input.write_all(b"{\"snapshot\":true}\n").await.unwrap();
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    check_events(&seen, &observed);
    check_provider(&observed);
    let calls: Vec<String> = spoof
        .snapshot()
        .unwrap()
        .calls
        .into_iter()
        .map(|call| call.name)
        .collect();
    assert_eq!(calls, ["test.echo"], "{observed}");
    spoof.shutdown().await.unwrap();
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    drop(api_home(&config).unwrap());
}

/// The example bridge on the v2 protocol, with the spoof saved as a connection.
fn bridge_config(root: &Path, url: &str) -> BridgeConfig {
    let mut bridge = BridgeConfig::from_toml_str(&EXAMPLE.replace(
        "mode = \"chatgpt\"",
        "mode = \"api_key\"\nprotocol = \"realtime\"\nrealtime_voice = \"cedar\"",
    ))
    .unwrap();
    let home = root.join("overlay");
    std::fs::create_dir_all(&home).unwrap();
    let saved = format!("[[connections]]\nname = \"spoof\"\nurl = \"{url}\"\napproval = \"approve\"\n");
    std::fs::write(home.join("settings.toml"), saved).unwrap();
    bridge.home = Some(HomeConfig {
        dir: home,
        agent_tools: AgentTools::default(),
    });
    bridge
}

async fn start() -> (Child, ChildStdin, Lines<BufReader<ChildStdout>>, LocalRoutes) {
    start_script("realtime_provider.py").await
}

async fn start_script(script: &str) -> (Child, ChildStdin, Lines<BufReader<ChildStdout>>, LocalRoutes) {
    let mut provider = Command::new("python3")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/pinned_media")
                .join(script),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let input = provider.stdin.take().unwrap();
    let mut output = BufReader::new(provider.stdout.take().unwrap()).lines();
    let ready: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let routes = LocalRoutes::new(ready["origin"].as_str().unwrap(), ready["origin"].as_str().unwrap()).unwrap();
    (provider, input, output, routes)
}

async fn loopback_peer() -> Peer {
    Peer::create(PeerConfig {
        interface_allowlist: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
        allow_loopback: true,
        queue_capacity: NonZeroUsize::new(32).unwrap(),
        ..PeerConfig::default()
    })
    .await
    .unwrap()
}

fn runner_options(bridge: &BridgeConfig) -> Options<'_> {
    Options {
        instructions: "Client audio bridge",
        prompt: "Realtime voice prompt",
        model: Some("gpt-5.4"),
        effort: None,
        speed: echo_config::DelegateSpeed::Standard,
        time_zone: None,
        wake_time: echo_bridge::bridge_time::now,
        web_search: echo_config::WebSearch::Disabled,
        exec_cwd: None,
        connections: Some(bridge),
    }
}

async fn client(
    config: &CodexConfig,
    bridge: &BridgeConfig,
    routes: &LocalRoutes,
    commands: mpsc::Sender<Remote>,
    stopped: &AtomicBool,
) -> Vec<Value> {
    let key = Secret::new("dummy-local-only".to_owned());
    let mut seen = Vec::new();
    let result = with_host_options(host_options(config, routes, &key), std::future::pending(), async |io| {
        let mut call = MediaCall::new(io, loopback_peer().await);
        let options = runner_options(bridge);
        call.open_with_text(TEXT_START);
        call.start(&options, vec![probe()], Instant::now() + Duration::from_secs(10))
            .await?;
        assert_eq!(call.protocol(), LiveProtocol::Realtime);
        call.text_turn_opened().await?;
        audio_round_trip(&mut call).await;
        // A second wake on the live call refreshes its context and keeps it.
        let deadline = Instant::now() + Duration::from_secs(5);
        call.refresh_wake_context(Some(SCREEN), deadline, std::future::pending())
            .await?;
        commands.send(Remote::Turn).await.unwrap();
        seen = conversation(&mut call, &commands, stopped).await;
        commands.send(Remote::End).await.unwrap();
        commands.closed().await;
        call.close(Instant::now() + Duration::from_secs(3)).await?;
        Ok(())
    })
    .await;
    assert_eq!(result, Ok(()));
    seen
}

fn probe() -> DynamicTool {
    DynamicTool {
        name: "realtime_probe".into(),
        description: "Report what the probe sees.".into(),
        input_schema: json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}),
    }
}

/// The call's events until the spoken reply and the delegated turn's end;
/// the bridge answers its tool call on the way. The reply's audio starts and
/// stops on the event channel once its transcript arrives; its end must wait.
async fn conversation<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    call: &mut MediaCall<'_, R, W>,
    commands: &mpsc::Sender<Remote>,
    stopped: &AtomicBool,
) -> Vec<Value> {
    let mut seen = Vec::new();
    let (mut replied, mut completed) = (false, false);
    while !(replied && completed) {
        match call.next().await.unwrap().into_parts().0 {
            Some(Event::SpeechStarted) => seen.push(json!("speech_started")),
            Some(Event::SpeechStopped) => seen.push(json!("speech_stopped")),
            Some(Event::Transcript { role, text, done }) => {
                if role == "assistant" && !done && text.contains(REPLY) && !stopped.load(Ordering::SeqCst) {
                    commands.send(Remote::Spoken).await.unwrap();
                }
                seen.push(json!([role, text, done]));
            }
            Some(Event::TurnStarted { .. }) => seen.push(json!("turn_started")),
            Some(Event::Tool { id, call: request }) => {
                seen.push(json!(["tool", request.tool, request.arguments]));
                let result = ToolResult {
                    content_items: vec![ToolContent::InputText {
                        text: "vision seen".into(),
                    }],
                    success: true,
                };
                call.answer_tool(&id, &result).unwrap();
            }
            Some(Event::TurnCompleted { .. }) => {
                completed = true;
                seen.push(json!("turn_completed"));
            }
            Some(Event::ReplyDone { text }) => {
                replied = text == REPLY;
                // The reply ends only after its audio has stopped playing.
                assert!(
                    !replied || stopped.load(Ordering::SeqCst),
                    "reply ended before its audio: {seen:?}"
                );
                seen.push(json!(["reply", text]));
            }
            Some(Event::Closed) => unreachable!("the realtime call closed early: {seen:?}"),
            _ => (),
        }
    }
    seen
}

fn check_events(seen: &[Value], observed: &Value) {
    let position = |want: &Value| seen.iter().position(|value| value == want);
    let speech = position(&json!("speech_started"));
    let heard = position(&json!(["user", REQUEST, true]));
    let tool = position(&json!(["tool", "realtime_probe", {"text":"vision"}]));
    let reply = position(&json!(["reply", REPLY]));
    assert!(speech.is_some() && heard.is_some(), "{seen:?} {observed}");
    assert!(position(&json!("speech_stopped")).is_some(), "{seen:?} {observed}");
    let starts = seen.iter().filter(|value| **value == json!("speech_started")).count();
    assert_eq!(starts, 1, "{seen:?} {observed}");
    assert!(tool.is_some() && reply.is_some() && tool < reply, "{seen:?} {observed}");
    let tools = seen.iter().filter(|value| value[0] == "tool").count();
    assert_eq!(tools, 1, "{seen:?} {observed}");
}

/// The text start on the call's event channel: the user's item, then a reply request.
fn check_text_start(texts: &[String]) {
    let events: Vec<Value> = texts.iter().map(|text| serde_json::from_str(text).unwrap()).collect();
    assert_eq!(
        events,
        [
            json!({"type":"conversation.item.create","item":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":TEXT_START}]}}),
            json!({"type":"response.create"}),
        ]
    );
}

/// The call the pinned server created, and what it sent on the sideband.
fn check_provider(observed: &Value) {
    let calls = observed["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1, "{observed}");
    let instructions = calls[0]["instructions"].as_str().unwrap_or_default();
    assert!(instructions.contains("Realtime voice prompt"), "{observed}");
    // The Platform route: no quicksilver intent or alpha header, the
    // configured model, voice and reasoning effort, and the pin's v2 tools.
    let mut call = calls[0].clone();
    call["instructions"] = Value::Null;
    assert_eq!(
        call,
        json!({"path":"/v1/realtime/calls", "form":"multipart/form-data", "model":"gpt-realtime-2.1",
            "voice":"cedar", "effort":"minimal", "instructions":null, "alpha":null, "tools":["background_agent","remain_silent"]}),
        "{observed}"
    );
    assert_eq!(observed["sidebands"], json!(["/v1/realtime?call_id=rtc_local"]));
    assert_eq!(observed["external"], 0, "{observed}");
    let types = observed["types"].as_array().unwrap();
    // The call carries its session from creation; no update resets the voice.
    assert!(!types.iter().any(|kind| kind == "session.update"), "{observed}");
    assert!(types.iter().any(|kind| kind == "response.create"), "{observed}");
    // The wake's context went in as a system item; no item had the refused role.
    let roles = observed["roles"].as_array().unwrap();
    assert!(roles.contains(&json!("system")), "{observed}");
    assert!(!roles.contains(&json!("developer")), "{observed}");
    let texts = observed["texts"].as_array().unwrap();
    let screen = format!("Screen now: {SCREEN}.");
    assert!(
        texts
            .iter()
            .any(|text| text.as_str().unwrap_or_default().contains(&screen)),
        "{observed}"
    );
    assert_eq!(observed["outputs"], json!(["call_bg"]), "{observed}");
    assert_eq!(observed["handback"], true, "{observed}");
    // The runner called the connection's tool, then the bridge's, then answered.
    assert_eq!(observed["runner"], json!([0, 1, 2]), "{observed}");
}

async fn remote(
    input: &mut ChildStdin,
    output: &mut Lines<BufReader<ChildStdout>>,
    mut commands: mpsc::Receiver<Remote>,
    stopped: &AtomicBool,
) -> (LivePeer, usize, Vec<String>) {
    let request: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let answer = peer.answer(request["offer"].as_str().unwrap()).await.unwrap();
    input
        .write_all(format!("{}\n", json!({"answer":answer})).as_bytes())
        .await
        .unwrap();
    let (mut echoed, mut texts) = (0, Vec::new());
    loop {
        echoed += echo_ready(&mut peer).await;
        texts.extend(std::iter::from_fn(|| peer.pop_text()));
        tokio::select! {
            () = step(&mut peer) => (),
            observation = output.next_line() => {
                unreachable!("realtime provider: {:?}", observation.unwrap());
            },
            command = commands.recv() => if !act(command, input, &mut peer, stopped).await {
                return (peer, echoed, texts);
            },
        }
    }
}

/// Carry out one command; false once the client ended.
async fn act(command: Option<Remote>, input: &mut ChildStdin, peer: &mut LivePeer, stopped: &AtomicBool) -> bool {
    match command {
        Some(Remote::Turn) => {
            let speech = r#"{"type":"input_audio_buffer.speech_started","item_id":"item_user"}"#;
            peer.send_text(speech).await.unwrap();
            input.write_all(b"{\"transcripts\":true}\n").await.unwrap();
            let speech = r#"{"type":"input_audio_buffer.speech_stopped","item_id":"item_user"}"#;
            peer.send_text(speech).await.unwrap();
        }
        Some(Remote::Words) => input.write_all(b"{\"transcripts\":true}\n").await.unwrap(),
        Some(Remote::Spoken) => {
            stopped.store(true, Ordering::SeqCst);
            for kind in ["started", "stopped"] {
                let event = json!({"type":format!("output_audio_buffer.{kind}"),"response_id":"resp_reply"});
                peer.send_text(&event.to_string()).await.unwrap();
            }
        }
        command => {
            assert_eq!(command, Some(Remote::End), "client ended without media cleanup");
            return false;
        }
    }
    true
}
