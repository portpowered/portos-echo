//! Observe saved settings through the embedded bridge and loopback Live.
use super::*;
use crate::codex_operator::fixture::embedded_voice::EmbeddedVoice;
use tokio::process::{Child, ChildStdin, ChildStdout, Command as ProcessCommand};

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_settings_binary_active_saves_exec_once_after_played_and_cleanup() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    super::super::add_binary_home(fixture.root());
    tokio::time::timeout(Duration::from_secs(23), replace_after_playback(&fixture, false))
        .await
        .map_err(|_| format!("active settings replacement stalled: {:?}", fixture.trace_events()))
        .unwrap();
}

async fn replace_after_playback(fixture: &EmbeddedVoice, delegated: bool) {
    let mut provider = Provider::start().await;
    let mut process = Process::spawn(&mut fixture.command_with_provider(&provider.origin));
    let pid = process.child.id().unwrap();
    let mut satellite = super::super::embedded_ready(fixture, &mut process).await;
    let identity = process_identity(pid);
    let root = fixture.root();
    let address = screen_address(&root.join("trace"), 0).await;
    wake(&mut satellite).await;
    let media = provider.answer().await;
    release_playback(fixture, address, &mut provider, &mut satellite, delegated).await;
    played_receipt(&mut process).await;
    finish_generation(root, &fixture.satellite, &mut process, Finish::Replace, (pid, identity)).await;
    stop_media(media).await;
    fixture.assert_released();
    assert_replaced(root, &mut process).await;
    if delegated {
        assert_delegation_before_exec(root, &mut provider).await;
    }
    provider.close().await;
}

async fn release_playback(
    fixture: &EmbeddedVoice,
    address: SocketAddr,
    provider: &mut Provider,
    satellite: &mut TcpStream,
    delegated: bool,
) {
    receive_playback(satellite, provider.send(json!({"transcripts":true}))).await;
    if delegated {
        provider.hold_delegation().await;
    }
    fixture.assert_owned();
    save_during_playback(fixture.root(), address).await;
    bridge_short::send(satellite, "played", json!({})).await;
    if delegated {
        pending_delegation(fixture, address).await;
        provider.release_delegation().await;
    }
}

async fn assert_replaced(root: &Path, process: &mut Process) {
    assert_eq!(process.stderr().await, "");
    let output = remaining_output(process).await;
    completed(root, Finish::Replace, &output);
}

async fn pending_delegation(fixture: &EmbeddedVoice, address: SocketAddr) {
    assert_eq!(binary_snapshot(address).await["restart_pending"], true);
    for event in [PREPARED, ATTEMPT, "bridge.run_completed"] {
        assert!(!fixture.trace_events().iter().any(|observed| observed == event));
    }
}

async fn assert_delegation_before_exec(root: &Path, provider: &mut Provider) {
    assert_eq!(message(&mut provider.output).await, json!({"sideband_closed":true}));
    let rows = trace(&root.join("trace"));
    let resolved = rows
        .iter()
        .position(|row| row["event"] == "delegation.resolved")
        .unwrap();
    assert_eq!(rows[resolved]["outcome"], "completed");
    assert!(resolved < rows.iter().position(|row| row["event"] == ATTEMPT).unwrap());
}

async fn played_receipt(process: &mut Process) {
    assert_eq!(
        process.line().await,
        r#"{"event":"bridge.run_completed","run_id":"run-1"}"#
    );
}

async fn stop_media(media: tokio::task::JoinHandle<()>) {
    media.abort();
    assert!(media.await.unwrap_err().is_cancelled());
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt echo-bridge and local Python"]
async fn t3_settings_binary_followup_off_settles_delegation_before_one_exec() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    let text = super::super::add_binary_home(fixture.root());
    std::fs::write(
        fixture.root().join("bridge.toml"),
        text.replace("[voice]", "[voice]\nsession_listen_enabled = false"),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(23), replace_after_playback(&fixture, true))
        .await
        .map_err(|_| format!("delegated settings replacement stalled: {:?}", fixture.trace_events()))
        .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt echo-bridge and local Python"]
async fn t3_settings_binary_eof_during_pending_restart_prevents_exec() {
    cancel_pending_restart(Finish::Eof).await;
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt echo-bridge and local Python"]
async fn t3_settings_binary_kill_during_pending_restart_prevents_exec() {
    cancel_pending_restart(Finish::Kill).await;
}

async fn cancel_pending_restart(finish: Finish) {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    super::super::add_binary_home(fixture.root());
    tokio::time::timeout(Duration::from_secs(23), cancelled(&fixture, finish))
        .await
        .map_err(|_| format!("pending settings cancellation stalled: {:?}", fixture.trace_events()))
        .unwrap();
}

async fn cancelled(fixture: &EmbeddedVoice, finish: Finish) {
    let mut provider = Provider::start().await;
    let mut process = Process::spawn(&mut fixture.command_with_provider(&provider.origin));
    let mut satellite = super::super::embedded_ready(fixture, &mut process).await;
    let root = fixture.root();
    let address = screen_address(&root.join("trace"), 0).await;
    wake(&mut satellite).await;
    let media = provider.answer().await;
    receive_playback(&mut satellite, provider.send(json!({"transcripts":true}))).await;
    fixture.assert_owned();
    save_during_playback(root, address).await;
    let (exit, stderr) = cancel_during_playback(finish, root, address, &mut process, &mut satellite).await;
    process.collect(exit).await;
    stop_media(media).await;
    assert_eq!(process.stderr().await, stderr);
    assert_cancelled(fixture);
    provider.close().await;
}

fn assert_cancelled(fixture: &EmbeddedVoice) {
    fixture.assert_released();
    let events = fixture.trace_events();
    assert_eq!(events.iter().filter(|event| *event == "settings.saved").count(), 2);
    assert!(!events.iter().any(|event| event == ATTEMPT));
}

async fn cancel_during_playback(
    finish: Finish,
    root: &Path,
    address: SocketAddr,
    process: &mut Process,
    satellite: &mut TcpStream,
) -> (i32, &'static str) {
    if finish == Finish::Kill {
        let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
        std::fs::write(root.join("logs/audit/bridge-kill"), b"").unwrap();
        acknowledge_flush(satellite).await;
        while bridge_wire_screen::state(&mut screen).await["message"]
            != "Kill switch enabled. Run echo-bridge kill --clear with your config."
        {}
        (1, "echo-bridge: control\n")
    } else {
        drop(process.input.take());
        acknowledge_flush(satellite).await;
        (0, "")
    }
}

async fn acknowledge_flush(satellite: &mut TcpStream) {
    let (header, payload) = playback_frame(satellite).await;
    assert_eq!(header["type"], "hassmic-flush");
    assert_eq!(payload, b"");
    bridge_short::send(satellite, "played", json!({})).await;
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_voice_overlay_listed_is_sent_and_traced() {
    exercise_voice("himari", Some("himari")).await;
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_voice_overlay_unlisted_is_omitted_and_traced() {
    exercise_voice("unlistedvoice", None).await;
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_voice_overlay_default_omits_without_a_drop() {
    exercise_voice("default", None).await;
}

async fn exercise_voice(overlay: &str, sent: Option<&str>) {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    super::super::add_binary_home(fixture.root());
    let home = fixture.root().join("agent-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(
        home.join("settings.toml"),
        format!("[codex]\nvoice = '{overlay}'\n[voice]\nsession_listen_enabled = false\n"),
    )
    .unwrap();
    tokio::time::timeout(Duration::from_secs(23), observe_voice(&fixture, overlay, sent))
        .await
        .map_err(|_| format!("voice overlay stalled: {:?}", fixture.trace_events()))
        .unwrap();
}

async fn observe_voice(fixture: &EmbeddedVoice, overlay: &str, sent: Option<&str>) {
    let mut provider = Provider::start().await;
    let mut process = Process::spawn(&mut fixture.command_with_provider(&provider.origin));
    let mut satellite = super::super::embedded_ready(fixture, &mut process).await;
    fixture.assert_owned();
    wake(&mut satellite).await;
    let media = provider.answer().await;
    receive_playback(&mut satellite, provider.send(json!({"transcripts":true}))).await;
    bridge_short::send(&mut satellite, "played", json!({})).await;
    played_receipt(&mut process).await;
    process.finish(0).await;
    stop_media(media).await;
    fixture.assert_released();
    assert_provider_voice(provider, sent).await;

    let dropped = overlay != "default" && sent.is_none();
    let warning = if dropped {
        "echo-bridge: codex.voice is not listed by the app server; using its default voice\n"
    } else {
        ""
    };
    assert_eq!(process.stderr().await, warning);
    check_voice_trace(fixture.root(), overlay, sent, dropped);
}

async fn assert_provider_voice(mut provider: Provider, sent: Option<&str>) {
    provider.send(json!({"call_voices":true})).await;
    assert_eq!(
        message(&mut provider.output).await,
        json!({"call_voices":[sent.unwrap_or("cove")]})
    );
    provider.close().await;
}

struct Provider {
    child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    origin: String,
}

impl Provider {
    async fn start() -> Self {
        let mut child = ProcessCommand::new("python3")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/provider.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = message(&mut output).await;
        let origin = ready["origin"].as_str().unwrap().to_owned();
        Self {
            child,
            input,
            output,
            origin,
        }
    }

    async fn send(&mut self, command: Value) {
        self.input.write_all(format!("{command}\n").as_bytes()).await.unwrap();
    }

    async fn answer(&mut self) -> tokio::task::JoinHandle<()> {
        let request = message(&mut self.output).await;
        let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
            .await
            .unwrap();
        let answer = peer.answer(request["offer"].as_str().unwrap()).await.unwrap();
        self.send(json!({"answer":answer})).await;
        tokio::spawn(async move {
            while !peer.ready() {
                step(&mut peer).await;
            }
            send_audio(&mut peer).await;
            loop {
                step(&mut peer).await;
            }
        })
    }

    async fn hold_delegation(&mut self) {
        self.send(json!({"settings_turn":true})).await;
        assert_eq!(message(&mut self.output).await, json!({"initialized":"settings-turn"}));
        self.send(json!({"transcripts":true})).await;
        assert_eq!(message(&mut self.output).await, json!({"held":"settings-turn"}));
    }

    async fn release_delegation(&mut self) {
        self.send(json!({"release_model":"settings-turn"})).await;
        assert_eq!(
            message(&mut self.output).await,
            json!({"released":"settings-turn","ingress":["settings-turn"]})
        );
        assert_eq!(message(&mut self.output).await, json!({"append":"settings-turn"}));
    }

    async fn close(mut self) {
        self.send(json!({"snapshot":true})).await;
        let snapshot = message(&mut self.output).await;
        assert_eq!(snapshot["calls"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["external"], 0);
        assert_eq!(snapshot["sidebands"], 1);
        drop(self.input);
        assert!(self.child.wait().await.unwrap().success());
    }
}

async fn message(output: &mut Lines<BufReader<ChildStdout>>) -> Value {
    serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap()
}

fn check_voice_trace(root: &Path, overlay: &str, sent: Option<&str>, dropped: bool) {
    let rows: Vec<_> = trace(&root.join("trace"))
        .into_iter()
        .filter(|row| {
            matches!(
                row["event"].as_str(),
                Some("call.voice_dropped" | "call.realtime_start_sent")
            )
        })
        .collect();
    assert_eq!(rows.len(), 1 + usize::from(dropped));
    if dropped {
        assert_eq!(rows[0]["event"], "call.voice_dropped");
        assert_eq!(rows[0]["configured_voice"], overlay);
        assert!(rows[0]["listed_count"].as_u64().unwrap() >= 9);
    }
    let start = &rows[usize::from(dropped)];
    assert_eq!(start["event"], "call.realtime_start_sent");
    assert_eq!(start["voice"], sent.unwrap_or("omitted"));
    assert_eq!(start["voice_listed"], sent.is_some());
}
