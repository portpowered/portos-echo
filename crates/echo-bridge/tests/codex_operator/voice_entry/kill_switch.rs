//! T3: the operator kill switch against the configured Codex owner.
use super::*;
use std::os::unix::fs::DirBuilderExt as _;

const KILLED: &str = "Kill switch enabled. Run echo-bridge kill --clear with your config.";

/// Health and screen report the kill, it survives a restart, and only `--clear` lifts it.
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_kill_reports_health_and_survives_restart() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let kill = ["kill", "--config", "bridge.toml"];
    fixture.invoke(&kill, 0, "kill-switch: on\n", "").await;
    for _ in 0..2 {
        generation(&fixture, true).await;
    }
    let clear = ["kill", "--config", "bridge.toml", "--clear"];
    fixture.invoke(&clear, 0, "kill-switch: off\n", "").await;
    generation(&fixture, false).await;
    fixture.assert_released();
}

/// An unreadable marker refuses both CLI verbs and the running owner fails closed as killed.
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_invalid_kill_marker_fails_closed() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let marker = fixture.root().join("logs/audit/bridge-kill");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(marker.parent().unwrap())
        .unwrap();
    std::fs::write(&marker, "synthetic private marker").unwrap();
    for args in [
        &["kill", "--config", "bridge.toml"][..],
        &["kill", "--config", "bridge.toml", "--clear"][..],
    ] {
        fixture.invoke(args, 1, "", "echo-bridge: control\n").await;
    }
    generation(&fixture, true).await;
    assert_eq!(std::fs::read(&marker).unwrap(), b"synthetic private marker");
    fixture.assert_released();
}

/// One process image from admission to EOF, with a fresh trace.
async fn generation(fixture: &EmbeddedVoice, killed: bool) {
    let path = fixture.root().join("trace");
    if path.exists() {
        std::fs::remove_file(&path).unwrap();
    }
    let mut process = Process::spawn(&mut fixture.command());
    let _satellite = admitted(fixture, &mut process).await;
    kill_switch(&path, killed).await;
    let address = screen_address(&path, 0).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    let state = presented(&mut screen, killed).await;
    if killed {
        assert_eq!(state, json!({"state":"error","relink":false,"message":KILLED}));
    } else {
        assert_eq!(state, json!({"state":"ready","message":"Echo Live ready"}));
    }
    completed(&mut process, 0, "").await;
    screen_ended(&mut screen).await;
    let enabled = trace(&path).iter().filter(|row| row["event"] == "kill.enabled").count();
    assert_eq!(enabled, usize::from(killed));
}

/// The kill is observed by the running owner's marker poll; wait for health to show it.
async fn kill_switch(path: &Path, expected: bool) {
    let rows = trace(path);
    let address = rows.iter().find(|row| row["event"] == "bridge.started").unwrap()["health_addr"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        loop {
            let response = health(&address, "GET", "/healthz").await;
            let body: Value = serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
            if body["kill_switch"] == expected {
                break;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    })
    .await
    .map_err(|_| format!("health never reported kill_switch={expected}"))
    .unwrap();
}

/// A stream opened before the kill reaches the screen may first show ready.
async fn presented(screen: &mut Lines<BufReader<tokio::net::TcpStream>>, killed: bool) -> Value {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        loop {
            let state = bridge_wire_screen::state(screen).await;
            if !killed || state["state"] != "ready" {
                break state;
            }
        }
    })
    .await
    .unwrap()
}
