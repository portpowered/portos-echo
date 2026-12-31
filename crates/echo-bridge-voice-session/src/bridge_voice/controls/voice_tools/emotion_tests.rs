//! T3: the voice tools offer `show_emotion` and the library tools only with
//! a served screen, route them, and give a realtime (v2) voice its own
//! `show_emotion` and guidance. The face catalog's own tests are in
//! `echo-bridge-world`.
use super::{Faces, TOOLS, Tools};
use crate::{bridge_screen::Screen, bridge_trace::Trace};
use echo_agent_api::ToolHost;
use echo_config::{BridgeConfig, ScreenConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn rows(trace: &std::path::Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

async fn served_screen(directory: &std::path::Path) -> Screen {
    let token = directory.join("pairing");
    std::fs::write(&token, "synthetic-screen-pair").unwrap();
    Screen::bind(Some(&ScreenConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        pairing_token_file: token,
        packs: Vec::new(),
        mouth_delay_ms: 200,
        captions: true,
        caption_readings: echo_config::CaptionReadings::Auto,
        caption_linger_ms: 2500,
        surface_idle_seconds: 300,
        clock: true,
        faces_from_transcript: true,
    }))
    .await
    .unwrap()
}

#[tokio::test]
async fn t3_show_emotion_is_offered_and_routed_only_with_a_served_screen() {
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    config.audit.log_dir = root.path().join("audit");
    let trace_path = root.path().join("trace");
    let mut trace = Trace::open(&trace_path, "api_key").unwrap();
    for served in [false, true] {
        let mut screen = if served {
            served_screen(root.path()).await
        } else {
            Screen::bind(None).await.unwrap()
        };
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let catalog = tools.catalog().await.unwrap();
        let names: Vec<_> = catalog.tools().iter().map(|tool| tool.name.as_str()).collect();
        let mut expected = vec!["extend_session", "end_session"];
        expected.extend(served.then_some(TOOLS).into_iter().flatten());
        expected.extend(["play_audio", "stop_audio", "upload_file"]);
        assert_eq!(names, expected);
        let (mut runner, mut voice) = (String::from("runner"), String::from("voice"));
        tools.append_guidance(&mut runner, &mut voice);
        assert_eq!(runner.contains(echo_config::RUNNER_EMOTION_GUIDANCE), served);
        assert_eq!(voice.contains(echo_config::LIVE_EMOTION_GUIDANCE), served);
        let (session, _wiring) = tools.session_parts().unwrap();
        let result = session
            .call_tool("show_emotion", json!({"name":"surprised"}), "1:t1:u1:c")
            .await;
        if served {
            // No page has loaded a pack, so nothing draws the face.
            let result = result.unwrap();
            assert!(!result.is_error);
            assert_eq!(result.content, json!({"skipped":"surprised","reason":"no_art"}));
        } else {
            // A headless bridge has no such tool: the policy host refuses it.
            assert!(result.is_err());
        }
        tools.close().await;
        screen.close().await.unwrap();
    }
    assert_eq!(rows(&trace_path, "emotion.shown"), Vec::<Value>::new());
    let skipped: Vec<_> = rows(&trace_path, "emotion.skipped")
        .iter()
        .map(|row| (row["name"].clone(), row["reason"].clone()))
        .collect();
    assert_eq!(skipped, [(json!("surprised"), json!("no_art"))]);
}

/// T3: only a realtime (v2) voice gets `show_emotion` as its own tool, never
/// the library tools, and the guidance that calls it; GPT-Live delegates.
#[tokio::test]
async fn t3_only_a_realtime_voice_gets_show_emotion_and_its_guidance() {
    use echo_config::LiveProtocol;
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    config.audit.log_dir = root.path().join("audit");
    let mut trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let mut screen = served_screen(root.path()).await;
    let spec = Faces::spec();
    let tool =
        json!({"type":"function","name":spec.name,"description":spec.description,"parameters":spec.input_schema});
    for protocol in [LiveProtocol::Live, LiveProtocol::Realtime, LiveProtocol::LiveApi] {
        config.live.protocol = protocol;
        let realtime = protocol == LiveProtocol::Realtime;
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let specs: Vec<_> = tools.client_tools().iter().map(|tool| tool.spec().clone()).collect();
        assert_eq!(specs, realtime.then(|| tool.clone()).into_iter().collect::<Vec<_>>());
        let (mut runner, mut voice) = (String::new(), String::new());
        tools.append_guidance(&mut runner, &mut voice);
        assert!(runner.contains(echo_config::RUNNER_EMOTION_GUIDANCE));
        assert_eq!(voice.contains(echo_config::REALTIME_EMOTION_GUIDANCE), realtime);
        let live = protocol == LiveProtocol::Live;
        assert_eq!(voice.contains(echo_config::LIVE_EMOTION_GUIDANCE), live);
        tools.close().await;
    }
    screen.close().await.unwrap();
}
