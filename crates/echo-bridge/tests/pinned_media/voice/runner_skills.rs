//! Configured T3 journey through the pinned app server and fake Wyoming/Responses/Live.
use super::*;
use std::{fs, future::Future};
use tokio::io::Lines;

pub(in crate::pinned_media) type Output = Lines<BufReader<tokio::process::ChildStdout>>;
const MODEL: &str = "gpt-6.1-sol";
const SKILLS: &str =
    "\n\nEnabled owner skills (use read_skill by name to load the body):\n- brief — Keep the reply brief.";
const BODY: &str = "Summarize the answer in one sentence.\n";

#[tokio::test]
async fn t3_pinned_runner_skills_reads_selected_body_and_refuses_disabled_and_unknown() {
    tokio::time::timeout(
        Duration::from_secs(25),
        Box::pin(configured_journey(Some("['brief']"), true, None)),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn t3_pinned_runner_skills_empty_and_omitted_keep_the_default_thread() {
    tokio::time::timeout(Duration::from_secs(25), async {
        tokio::join!(
            Box::pin(configured_journey(None, false, None)),
            Box::pin(configured_journey(Some("[]"), false, None))
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn t3_pinned_runner_skills_disabled_preserves_mcp_name_and_alias() {
    tokio::time::timeout(Duration::from_secs(25), async {
        tokio::join!(
            Box::pin(configured_journey(None, false, Some("read.skill"))),
            Box::pin(configured_journey(Some("[]"), false, Some("read_skill")))
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn t3_pinned_runner_skills_unknown_selection_exits_before_runtime() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let wyoming = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
    configure_skills(root, wyoming.local_addr().unwrap().port(), Some("['unlisted']"));
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        launch(root, &loopback_origin(provider.local_addr().unwrap().port())).wait_with_output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"echo-bridge: codex.skills[0]: unknown skill\n");
    for name in ["trace", "home"] {
        assert!(!root.join(name).exists(), "startup created {name}");
    }
    for listener in [wyoming, provider] {
        assert_eq!(
            listener.into_std().unwrap().accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
    writeln!(
        std::io::stderr(),
        "runner skills invalid selection: exit 2, no runtime effects"
    )
    .unwrap();
}

async fn configured_journey(selection: Option<&str>, enabled: bool, mcp: Option<&str>) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = configure_skills(root, listener.local_addr().unwrap().port(), selection);
    let (mut provider, mut control, mut observed) = start_provider();
    let ready = read_json(&mut observed).await;
    let origin = ready["origin"].as_str().unwrap();
    let tools = declarations(enabled, mcp);
    if let Some(name) = mcp {
        configure_mcp(root, origin, name);
    }
    send_json(
        &mut control,
        json!({"runner_skills":tools,"skills_enabled":enabled,"skills_mcp":mcp}),
    )
    .await;
    assert_eq!(read_json(&mut observed).await, json!({"initialized":"runner-skills"}));
    let mut bridge = launch(root, origin);
    let (mut satellite, mut stdin, mut peer, mut stdout) = Box::pin(admit_journey(
        root,
        &listener,
        &config,
        &mut bridge,
        &mut control,
        &mut observed,
    ))
    .await;
    observe_journey(
        enabled,
        mcp,
        &mut peer,
        (&mut stdin, &mut stdout),
        &mut control,
        &mut observed,
    )
    .await;
    drop(stdin);
    acknowledge_cut(&mut satellite).await;
    let output = bridge.wait_with_output().await.unwrap();
    drop(stdout);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    peer.close();
    drop(control);
    assert!(provider.wait().await.unwrap().success());
    drop(api_home(&config).unwrap());
}

/// Admits the bridge and connects its call. The bridge's stdout comes back
/// open: a closed pipe fails its next `bridge.*` line.
pub(in crate::pinned_media) async fn admit_journey(
    root: &Path,
    listener: &TcpListener,
    config: &CodexConfig,
    bridge: &mut tokio::process::Child,
    control: &mut tokio::process::ChildStdin,
    observed: &mut Output,
) -> (TcpStream, tokio::process::ChildStdin, LivePeer, Output) {
    let mut stdin = bridge.stdin.take().unwrap();
    let (mut satellite, _) = listener.accept().await.unwrap();
    let mut stdout = BufReader::new(bridge.stdout.take().unwrap()).lines();
    admit(&mut satellite, &mut stdout, config).await;
    let mut screen = lifecycle::screen(root).await;
    wake(&mut satellite).await;
    let mut peer = connect_provider(control, observed).await;
    let connected =
        async { while lifecycle::next_frame(&mut screen).await.unwrap()["state"]["state"] != "connected" {} };
    await_connected(&mut peer, &mut stdin, &mut stdout, connected).await;
    (satellite, stdin, peer, stdout)
}

async fn observe_journey(
    enabled: bool,
    mcp: Option<&str>,
    peer: &mut LivePeer,
    (stdin, stdout): (&mut tokio::process::ChildStdin, &mut Output),
    control: &mut tokio::process::ChildStdin,
    observed: &mut Output,
) {
    send_json(control, json!({"session":true})).await;
    let context = voice_context(&read_json(observed).await);
    send_json(control, json!({"transcripts":true})).await;
    let appended = tokio::select! {
        value = drive_peer(peer, read_json(observed)) => value,
        () = tick_clock(stdin, stdout) => unreachable!("the clock driver runs until the receipt"),
    };
    assert_eq!(appended, json!({"append":"runner-skills"}));
    send_json(control, json!({"snapshot":"runner-skills"})).await;
    let provider = read_json(observed).await;
    assert_runner_snapshot(&provider, &context, enabled, mcp);
}

fn assert_runner_snapshot(provider: &Value, context: &str, enabled: bool, mcp: Option<&str>) {
    check_runner_prompt(provider, context, enabled);
    assert_eq!(provider["external"], 0);
    assert_eq!(provider["appends"], json!(["runner-skills"]));
    if let Some(name) = mcp {
        check_mcp_results(provider, name);
    } else if enabled {
        check_skill_results(provider);
    } else {
        assert_eq!(
            provider["models"],
            json!([{"tools":["functions.extend_session","functions.end_session","functions.show_emotion","functions.list_emotes","functions.get_emote","functions.save_emote","functions.remove_emote","functions.play_audio","functions.stop_audio","functions.upload_file"],"outputs":0}])
        );
        assert_eq!(provider["skill_outputs"], json!([]));
    }
}

pub(super) fn start_provider() -> (tokio::process::Child, tokio::process::ChildStdin, Output) {
    let mut provider = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/provider.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let control = provider.stdin.take().unwrap();
    let observed = BufReader::new(provider.stdout.take().unwrap()).lines();
    (provider, control, observed)
}

pub(in crate::pinned_media) async fn acknowledge_cut(satellite: &mut TcpStream) {
    loop {
        let (header, payload) = read_wire(satellite).await;
        assert_eq!(payload, b"");
        match header["type"].as_str().unwrap() {
            "audio-start" => (),
            "hassmic-thinking" => {
                let thinking = header["data"]["thinking"].as_bool().unwrap();
                assert_eq!(header["data"], json!({"thinking":thinking}));
            }
            kind => {
                assert_eq!(kind, "hassmic-flush");
                send(satellite, "played", json!({}), vec![]).await;
                return;
            }
        }
    }
}

pub(in crate::pinned_media) async fn drive_peer<T>(peer: &mut LivePeer, work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            () = step(peer) => (),
            value = &mut work => return value,
        }
    }
}

async fn await_connected(
    peer: &mut LivePeer,
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut Output,
    connected: impl Future<Output = ()>,
) {
    tokio::select! {
        () = drive_peer(peer, connected) => (),
        () = tick_clock(stdin, stdout) => (),
    }
}

// The executable uses paused time. Run its protocol timers while ICE and
// DTLS negotiate, and use the Connected frame as the readiness barrier.
pub(in crate::pinned_media) async fn tick_clock(stdin: &mut tokio::process::ChildStdin, stdout: &mut Output) {
    tick_until(stdin, stdout, |_| false).await;
}

pub(super) async fn tick_until(
    stdin: &mut tokio::process::ChildStdin,
    stdout: &mut Output,
    complete: impl Fn(&Value) -> bool,
) {
    let mut ticks = tokio::time::interval(Duration::from_millis(20));
    loop {
        ticks.tick().await;
        send_json(stdin, json!({"action":"advance_clock","milliseconds":20})).await;
        let observed = read_json(stdout).await;
        if complete(&observed) {
            return;
        }
        assert_eq!(observed, json!({"event":"bridge.clock_advanced","milliseconds":20}));
    }
}

pub(super) fn configure_skills(root: &Path, port: u16, selection: Option<&str>) -> CodexConfig {
    let config = configure(root, port);
    let prompts = root.join("agent-home/prompts");
    fs::create_dir_all(&prompts).unwrap();
    fs::write(prompts.join("runner.md"), "Fixture runner.").unwrap();
    fs::write(prompts.join("voice.md"), "Fixture voice.").unwrap();
    for (name, content) in [
        ("brief", include_str!("../../../../../examples/skills/brief/SKILL.md")),
        (
            "unused",
            "---\nname: unused\ndescription: Disabled description.\n---\nDisabled body.\n",
        ),
    ] {
        let skill = root.join("agent-home/skills").join(name);
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), content).unwrap();
    }
    let file = root.join("bridge.toml");
    let base = fs::read_to_string(&file).unwrap();
    let selection = selection.map_or_else(String::new, |value| format!("skills = {value}\n"));
    fs::write(
        file,
        format!(
            "{base}web_search = 'disabled'\ndelegate_model = '{MODEL}'\n{selection}\n[home]\ndir = '{}'\nagent_tools = false\n",
            root.join("agent-home").display()
        ),
    )
    .unwrap();
    config
}

fn loopback_origin(port: u16) -> String {
    const LOOPBACK: &str = "http://127.0.0.1";
    format!("{LOOPBACK}:{port}")
}

fn configure_mcp(root: &Path, origin: &str, name: &str) {
    let file = root.join("bridge.toml");
    let mcp = format!(
        "[[mcp.server]]\nname = 'fixture'\nurl = '{origin}/skills-mcp'\nauth = 'none'\nallow_tools = ['{name}']"
    );
    let config = fs::read_to_string(&file).unwrap().replace("[mcp]\nserver = []", &mcp);
    fs::write(file, config).unwrap();
}

async fn connect_provider(control: &mut tokio::process::ChildStdin, observed: &mut Output) -> LivePeer {
    let offer = read_json(observed).await;
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let offer = offer["offer"].as_str().unwrap();
    loopback_offer(offer);
    let answer = peer.answer(offer).await.unwrap();
    send_json(control, json!({"answer":answer})).await;
    peer
}

pub(super) async fn send_json(control: &mut tokio::process::ChildStdin, value: Value) {
    control.write_all(format!("{value}\n").as_bytes()).await.unwrap();
}

pub(super) async fn read_json(output: &mut Output) -> Value {
    serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap()
}

pub(super) fn voice_context(observed: &Value) -> String {
    let voice = observed["session"]["instructions"].as_str().unwrap();
    // The bridge serves the screen, so the faces' guidance follows the voice file.
    let expected = format!(
        "{}\n\nFixture voice.\n\n{}\n",
        echo_config::LIVE_SESSION_GUIDANCE,
        echo_config::LIVE_EMOTION_GUIDANCE
    );
    let context = voice.strip_prefix(&expected).unwrap();
    assert!(context.starts_with("[Call-start context: "));
    assert!(context.ends_with("UTC+00:00; local offset unavailable]")); // lint-rules: allow-literal UTC calendar expectation, never an endpoint
    assert_eq!(context.lines().count(), 1);
    assert_eq!(
        observed,
        &json!({"session":{"instructions":voice,"initial_items":[{
            "type":"message","role":"developer","content":[{"type":"input_text","text":voice}]
        }]}})
    );
    writeln!(std::io::stderr(), "runner skills Live prompt: {observed}").unwrap();
    context.into()
}

pub(super) fn declarations(enabled: bool, mcp: Option<&str>) -> Vec<Value> {
    let mut tools = vec![
        json!({"name":"extend_session","description":"Extend listening for this voice session within its configured bound.",
            "inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":1}},"required":["seconds"],"additionalProperties":false}}),
        json!({"name":"end_session","description":"End this voice session now, stopping any reply and work still in progress.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        crate::pinned_media::show_emotion_tool(),
    ];
    tools.extend(crate::pinned_media::emote_and_audio_tools());
    if enabled {
        tools.push(json!({"name":"read_skill","description":"Read the Markdown body of an enabled owner skill.",
            "inputSchema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}}));
    }
    if mcp.is_some() {
        tools.insert(
            0,
            json!({"name":"read_skill","description":"Fixture MCP reader.",
            "inputSchema":{"type":"object","properties":{"name":{"type":"string"}},
                "required":["name"],"additionalProperties":false}}),
        );
    }
    tools
}

pub(super) fn check_runner_prompt(observed: &Value, context: &str, enabled: bool) {
    let skills = if enabled { SKILLS } else { "" };
    let runner = format!(
        "Fixture runner.\n\n{}\n{context}{skills}\n\n{}",
        echo_config::RUNNER_SESSION_GUIDANCE,
        echo_config::RUNNER_EMOTION_GUIDANCE
    );
    assert_eq!(observed["runner_prompt"], runner);
}

fn check_mcp_results(provider: &Value, name: &str) {
    assert_eq!(
        provider["mcp_calls"],
        json!([{"name":name,"arguments":{"name":"brief"}}])
    );
    assert_eq!(provider["skill_outputs"].as_array().unwrap().len(), 2);
    let result = json!([{"type":"text","text":"MCP delivered brief."}]).to_string();
    for (index, (id, text)) in [
        ("skill-brief", result.as_str()),
        ("skill-malformed", "tool request refused"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(provider["skill_outputs"][index]["call_id"], id);
        assert_eq!(provider["skill_outputs"][index]["output"], text);
    }
}

fn check_skill_results(provider: &Value) {
    let output = provider["skill_outputs"].as_array().unwrap();
    assert_eq!(output.len(), 4);
    for (index, (name, payload)) in [
        ("brief", json!({"body":BODY})),
        ("unused", json!({"error":"skill_not_enabled"})),
        ("unlisted", json!({"error":"skill_not_enabled"})),
        ("malformed", json!({"error":"invalid_arguments"})),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(output[index]["call_id"], format!("skill-{name}"));
        assert_eq!(output[index]["output"], payload.to_string());
    }
}
