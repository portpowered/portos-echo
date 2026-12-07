//! T3: a `realtime` (v2) call through the pinned app server and patch 0005.
//! The pinned server creates the call on the Platform route and joins its
//! sideband; the fake scripts the user's turn as the Realtime API sends it,
//! with an image item another client added. The `background_agent` call
//! becomes a delegated turn whose tool call the bridge answers, and the
//! handoff's completion is spoken back.
use super::*;
use echo_codex::{
    DynamicTool,
    codex_protocol::{ToolContent, ToolResult},
};
use echo_config::{BridgeConfig, LiveProtocol};

const EXAMPLE: &str = include_str!("../../../../../examples/bridge.example.toml");
const REQUEST: &str = "Call realtime_probe with text vision and report the result.";
const REPLY: &str = "probe result: vision seen";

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
    let bridge = BridgeConfig::from_toml_str(&EXAMPLE.replace(
        "mode = \"chatgpt\"",
        "mode = \"api_key\"\nprotocol = \"realtime\"\nrealtime_voice = \"cedar\"",
    ))
    .unwrap();
    let (mut provider, mut input, mut output, routes) = start().await;
    let (commands, receive) = mpsc::channel(2);
    let remote = remote(&mut input, &mut output, receive);
    let client = client(&config, &bridge, &routes, commands);
    let (seen, (mut remote, echoed)) = tokio::join!(client, remote);
    remote.close();
    assert!((4..=8).contains(&echoed), "remote echoed {echoed} packets");
    input.write_all(b"{\"snapshot\":true}\n").await.unwrap();
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    check_events(&seen, &observed);
    check_provider(&observed);
    drop(input);
    assert!(provider.wait().await.unwrap().success());
    drop(api_home(&config).unwrap());
}

async fn start() -> (Child, ChildStdin, Lines<BufReader<ChildStdout>>, LocalRoutes) {
    let mut provider = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/realtime_provider.py"))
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

async fn client(
    config: &CodexConfig,
    bridge: &BridgeConfig,
    routes: &LocalRoutes,
    commands: mpsc::Sender<bool>,
) -> Vec<Value> {
    let key = Secret::new("dummy-local-only".to_owned());
    let mut seen = Vec::new();
    let result = with_host_options(host_options(config, routes, &key), std::future::pending(), async |io| {
        let peer = Peer::create(PeerConfig {
            interface_allowlist: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            allow_loopback: true,
            queue_capacity: NonZeroUsize::new(32).unwrap(),
            ..PeerConfig::default()
        })
        .await
        .unwrap();
        let mut call = MediaCall::new(io, peer);
        let options = Options {
            instructions: "Client audio bridge",
            prompt: "Realtime voice prompt",
            model: Some("gpt-5.4"),
            effort: None,
            speed: echo_config::DelegateSpeed::Standard,
            time_zone: None,
            web_search: echo_config::WebSearch::Disabled,
            exec_cwd: None,
            connections: Some(bridge),
        };
        call.start(&options, vec![probe()], Instant::now() + Duration::from_secs(10))
            .await?;
        assert_eq!(call.protocol(), LiveProtocol::Realtime);
        audio_round_trip(&mut call).await;
        commands.send(true).await.unwrap();
        seen = conversation(&mut call).await;
        commands.send(false).await.unwrap();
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
/// the bridge answers the one tool call on the way.
async fn conversation<R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    call: &mut MediaCall<'_, R, W>,
) -> Vec<Value> {
    let mut seen = Vec::new();
    let (mut replied, mut completed) = (false, false);
    while !(replied && completed) {
        match call.next().await.unwrap().into_parts().0 {
            Some(Event::SpeechStarted) => seen.push(json!("speech_started")),
            Some(Event::Transcript { role, text, done }) => seen.push(json!([role, text, done])),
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
                replied = true;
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
    assert!(tool.is_some() && reply.is_some() && tool < reply, "{seen:?} {observed}");
    let tools = seen.iter().filter(|value| value[0] == "tool").count();
    assert_eq!(tools, 1, "{seen:?} {observed}");
}

/// The call the pinned server created, and what it sent on the sideband.
fn check_provider(observed: &Value) {
    let calls = observed["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 1, "{observed}");
    let instructions = calls[0]["instructions"].as_str().unwrap_or_default();
    assert!(instructions.contains("Realtime voice prompt"), "{observed}");
    // The Platform route: no quicksilver intent or alpha header, the
    // configured model and voice, and the pin's v2 tools.
    let mut call = calls[0].clone();
    call["instructions"] = Value::Null;
    assert_eq!(
        call,
        json!({"path":"/v1/realtime/calls", "form":"multipart/form-data", "model":"gpt-realtime-2.1",
            "voice":"cedar", "instructions":null, "alpha":null, "tools":["background_agent","remain_silent"]}),
        "{observed}"
    );
    assert_eq!(observed["sidebands"], json!(["/v1/realtime?call_id=rtc_local"]));
    assert_eq!(observed["external"], 0, "{observed}");
    let types = observed["types"].as_array().unwrap();
    // The call carries its session from creation; no update resets the voice.
    assert!(!types.iter().any(|kind| kind == "session.update"), "{observed}");
    assert!(types.iter().any(|kind| kind == "response.create"), "{observed}");
    assert_eq!(observed["outputs"], json!(["call_bg"]), "{observed}");
    assert_eq!(observed["handback"], true, "{observed}");
    assert_eq!(observed["runner"], json!([0, 1]), "{observed}");
}

async fn remote(
    input: &mut ChildStdin,
    output: &mut Lines<BufReader<ChildStdout>>,
    mut commands: mpsc::Receiver<bool>,
) -> (LivePeer, usize) {
    let request: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let answer = peer.answer(request["offer"].as_str().unwrap()).await.unwrap();
    input
        .write_all(format!("{}\n", json!({"answer":answer})).as_bytes())
        .await
        .unwrap();
    let mut echoed = 0;
    loop {
        echoed += echo_ready(&mut peer).await;
        tokio::select! {
            () = step(&mut peer) => (),
            observation = output.next_line() => {
                unreachable!("realtime provider: {:?}", observation.unwrap());
            },
            command = commands.recv() => match command {
                Some(true) => input.write_all(b"{\"transcripts\":true}\n").await.unwrap(),
                command => {
                    assert_eq!(command, Some(false), "client ended without media cleanup");
                    return (peer, echoed);
                },
            },
        }
    }
}
