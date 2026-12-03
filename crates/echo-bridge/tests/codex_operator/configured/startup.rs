//! T3 startup overlay validation through the delivered CLI.
use super::*;
use std::time::Duration;

// Exercise each rejected file through the delivered CLI, paired SSE and loopback peers.
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_settings_overlay_invalid_startup_reports_and_ignores_entire_file() {
    const BAD_VALUE: &str = "[voice]\nsession_listen_seconds=1\n[agent]\ndaily_request_cap=3\n";
    const VALUE_REASON: &str = "voice.session_listen_seconds: must be within 3..=300";
    for (overlay, reason, deprecated) in [
        (BAD_VALUE, VALUE_REASON, false),
        ("[voice", "settings.toml: invalid TOML syntax", false),
        (BAD_VALUE, VALUE_REASON, true),
    ] {
        rejected_overlay(overlay, reason, deprecated).await;
    }
}

async fn rejected_overlay(overlay: &str, reason: &str, deprecated: bool) {
    use super::super::fixture::embedded_voice::EmbeddedVoice;
    use super::restart::{add_binary_home, embedded_ready};

    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    add_binary_home(fixture.root());
    let base = fixture.root().join("bridge.toml");
    let text = overlay_test_base(&base, deprecated);
    let home = fixture.root().join("agent-home");
    std::fs::create_dir(&home).unwrap();
    let overlay_path = home.join("settings.toml");
    std::fs::write(&overlay_path, overlay).unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    let _satellite = embedded_ready(&fixture, &mut process).await;
    fixture.assert_owned();
    let path = fixture.root().join("trace");
    check_rejected_startup(&mut process, &path, reason, deprecated).await;
    fixture.assert_released();
    assert_eq!(std::fs::read(&base).unwrap(), text.as_bytes());
    assert_eq!(std::fs::read(&overlay_path).unwrap(), overlay.as_bytes());
    check_ignored_trace(&path, &home);
}

async fn check_rejected_startup(process: &mut Process, path: &Path, reason: &str, deprecated: bool) {
    let address = screen_address(path, 0).await;
    let message = format!("settings.toml: ignored overlay: {reason}");
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"error", "relink":false, "message": message})
    );
    let snapshot = super::restart::binary_snapshot(address).await;
    assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], "500");
    process.finish(0).await;
    let deprecation = if deprecated {
        "echo-bridge: agent.max_tool_calls: deprecated and ignored\n"
    } else {
        ""
    };
    assert_eq!(process.stderr().await, format!("{deprecation}echo-bridge: {message}\n"));
}

fn overlay_test_base(base: &Path, deprecated: bool) -> String {
    let text = std::fs::read_to_string(base).unwrap();
    if !deprecated {
        return text;
    }
    let text = text.replace("[agent]", "[agent]\nmax_tool_calls = 1");
    std::fs::write(base, &text).unwrap();
    text
}

fn check_ignored_trace(path: &Path, home: &Path) {
    let rows = trace(path);
    let warnings: Vec<_> = rows.iter().filter(|row| row["event"] == "settings.ignored").collect();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["reason"], "invalid_config");
    assert_eq!(warnings[0].as_object().unwrap().len(), 4);
    assert!(
        !serde_json::to_string(&rows)
            .unwrap()
            .contains(&home.display().to_string())
    );
}
