//! Observe saved voice settings through the embedded bridge and loopback Live.
use super::*;
use crate::codex_operator::fixture::embedded_voice::EmbeddedVoice;
use tokio::process::{ChildStdin, ChildStdout};

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_voice_overlay_listed_is_sent_and_traced() {
    exercise_voice("himari", Some("himari")).await;
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and local Python"]
async fn t3_voice_overlay_unlisted_is_omitted_and_traced() {
    exercise_voice("unlisted-voice", None).await;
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
        .unwrap_or_else(|_| panic!("voice overlay stalled: {:?}", fixture.trace_events()));
}

async fn observe_voice(fixture: &EmbeddedVoice, overlay: &str, sent: Option<&str>) {
    let mut provider = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pinned_media/provider.py"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = provider.stdin.take().unwrap();
    let mut output = BufReader::new(provider.stdout.take().unwrap()).lines();
    let ready = message(&mut output).await;
    let mut process = Process::spawn(&mut fixture.command_with_provider(ready["origin"].as_str().unwrap()));
    let mut satellite = super::super::embedded_ready(fixture, &mut process).await;
    fixture.assert_owned();
    wake(&mut satellite).await;
    let media = answering(&mut input, &mut output).await;
    receive_playback(&mut satellite, send_provider(&mut input, json!({"transcripts":true}))).await;
    bridge_short::send(&mut satellite, "played", json!({})).await;
    assert_eq!(
        process.line().await,
        r#"{"event":"bridge.run_completed","run_id":"run-1"}"#
    );
    process.finish(0).await;
    media.abort();
    assert!(media.await.unwrap_err().is_cancelled());
    fixture.assert_released();

    send_provider(&mut input, json!({"call_voices":true})).await;
    assert_eq!(
        message(&mut output).await,
        json!({"call_voices":[sent.unwrap_or("cove")]})
    );
    send_provider(&mut input, json!({"snapshot":true})).await;
    let snapshot = message(&mut output).await;
    assert_eq!(snapshot["calls"].as_array().unwrap().len(), 1);
    assert_eq!(snapshot["external"], 0);
    assert_eq!(snapshot["sidebands"], 1);
    drop(input);
    assert!(provider.wait().await.unwrap().success());

    let dropped = overlay != "default" && sent.is_none();
    let warning = if dropped {
        "echo-bridge: codex.voice is not listed by the app server; using its default voice\n"
    } else {
        ""
    };
    assert_eq!(process.stderr().await, warning);
    check_voice_trace(fixture.root(), overlay, sent, dropped);
}

async fn answering(input: &mut ChildStdin, output: &mut Lines<BufReader<ChildStdout>>) -> tokio::task::JoinHandle<()> {
    let request = message(output).await;
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std())
        .await
        .unwrap();
    let answer = peer.answer(request["offer"].as_str().unwrap()).await.unwrap();
    send_provider(input, json!({"answer":answer})).await;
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

async fn message(output: &mut Lines<BufReader<ChildStdout>>) -> Value {
    serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap()
}

async fn send_provider(input: &mut ChildStdin, command: Value) {
    input.write_all(format!("{command}\n").as_bytes()).await.unwrap();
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
