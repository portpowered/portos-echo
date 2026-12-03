//! T3: configured startup, recovery and authenticated settings on loopback.
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
use super::fixture::embedded_voice::EmbeddedVoice;
use super::*;
#[path = "configured/binary_turn.rs"]
mod binary_turn;
mod clock;
#[path = "configured/restart.rs"]
mod restart;
mod restart_muse;
#[path = "configured/restart_v2.rs"]
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
mod restart_v2;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
pub(super) use restart::{add_binary_home, embedded_ready};
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
pub(super) use restart_v2::configure_portos;
#[path = "configured/screen_signin.rs"]
mod screen_signin;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
mod startup;
#[path = "configured/turn.rs"]
mod turn;
use echo_bridge::{Error, bridge_voice::Configured};
use echo_link::fake::{Command, FakeConnector, Observer};

// A device that cannot be reached at startup is not a reason to exit: the
// error is shown and traced, and the bridge retries until it is ready.
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_refused_device_shows_error_then_retries_to_ready() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let path = fixture.root().join("trace");
    let mut process = Process::spawn(fixture.command().arg("--sim-clock"));
    let mut refused = fixture.ready_socket(&mut process).await;
    tokio::time::timeout(Duration::from_secs(5), refuse_registration(&mut refused))
        .await
        .expect("first Wyoming registration did not arrive");
    drop(refused);
    let address = screen_address(&path, 0).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    tokio::time::timeout(Duration::from_secs(5), assert_device_refused(&mut screen))
        .await
        .unwrap_or_else(|_| panic!("device refusal did not reach the screen: {:?}", fixture.trace_events()));
    assert!(process.child.try_wait().unwrap().is_none());
    super::voice_entry::assert_no_dial(&fixture.satellite).await;
    super::idle_probe::advance(&mut process, 1001).await;
    let mut satellite = restart::embedded_ready(&fixture, &mut process).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"ready","message":"Echo Live ready"})
    );
    fixture.assert_owned();
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    assert_eq!(satellite.read(&mut [0]).await.unwrap(), 0);
    super::voice_entry::screen_ended(&mut screen).await;
    fixture.assert_released();
    assert_eq!(fixture.refreshes(), 0);
    presentation_released(&path, "chatgpt", true);
    assert_device_retry_trace(&path);
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn refuse_registration(satellite: &mut tokio::net::TcpStream) {
    assert_eq!(bridge_short::read(satellite).await.0["type"], "run-satellite");
    assert_eq!(bridge_short::read(satellite).await.0["type"], "describe");
    satellite.shutdown().await.unwrap();
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn assert_device_refused(screen: &mut Lines<BufReader<tokio::net::TcpStream>>) {
    loop {
        let state = bridge_wire_screen::state(screen).await;
        if state["state"] == "error" {
            assert_eq!(
                state,
                json!({"state":"error","message":"Conversation unavailable. Try another wake.","relink":false})
            );
            return;
        }
        assert_ne!(state["message"], "Echo Live ready");
    }
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
fn assert_device_retry_trace(path: &Path) {
    let rows = trace(path);
    let count = |event: &str| rows.iter().filter(|row| row["event"] == event).count();
    assert_eq!((count("bridge.error"), count("bridge.ready")), (0, 1));
    let retries: Vec<_> = rows.iter().filter(|row| row["event"] == "bridge.recovering").collect();
    assert_eq!(retries.len(), 1);
    assert_eq!(
        (&retries[0]["reason"], &retries[0]["attempt"], &retries[0]["delay_ms"]),
        (&json!("wyoming"), &json!(1), &json!(1000))
    );
    assert_eq!(count("live.created"), 0);
}

pub(super) fn config(fixture: &Fixture) -> echo_config::BridgeConfig {
    let mut config = echo_config::BridgeConfig::load(fixture.directory.path().join("bridge.toml")).unwrap();
    config.audit.log_dir = fixture.directory.path().join("audit");
    config.live.credential_file = fixture.directory.path().join("nominated-key");
    config
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_settings_runtime_mounts_authorized_host_and_releases_before_restart() {
    for restart in [false, true] {
        let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
        let home = fixture.root().join("agent-home");
        add_binary_home(fixture.root());
        seed_settings(&home);
        let path = fixture.root().join("trace");
        let mut process = Process::spawn(&mut fixture.command());
        let mut satellite = embedded_ready(&fixture, &mut process).await;
        let address = screen_address(&path, 0).await;
        let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
        assert_eq!(
            bridge_wire_screen::state(&mut screen).await["message"],
            "Echo Live ready"
        );
        settings_runtime_requests(address, &home).await;
        presentation_owned(&path);
        fixture.assert_owned();
        assert_mount_snapshot(address, "8").await;
        let replacement = if restart {
            Some(replace_settings(&fixture, &path, address, &mut screen, &mut process).await)
        } else {
            None
        };
        process.finish(0).await;
        assert_eq!(process.stderr().await, "");
        assert_eq!(satellite.read(&mut [0]).await.unwrap(), 0);
        if let Some(mut replacement) = replacement {
            assert_eq!(replacement.read(&mut [0]).await.unwrap(), 0);
        } else {
            super::voice_entry::screen_ended(&mut screen).await;
        }
        fixture.assert_released();
        assert_mount_lifecycle(&path, restart);
    }
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn replace_settings(
    fixture: &EmbeddedVoice,
    path: &Path,
    address: SocketAddr,
    screen: &mut Lines<BufReader<tokio::net::TcpStream>>,
    process: &mut Process,
) -> tokio::net::TcpStream {
    assert_eq!(
        settings_runtime_patch(address, json!({"agent":{"daily_request_cap":"3"}})).await,
        json!({"version":1,"restart_pending":true})
    );
    assert_eq!(
        bridge_wire_screen::state(screen).await,
        json!({"state":"ready","message":"Restarting bridge..."})
    );
    super::voice_entry::screen_ended(screen).await;
    let replacement = embedded_ready(fixture, process).await;
    fixture.assert_owned();
    assert_mount_snapshot(screen_address(path, 1).await, "3").await;
    replacement
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn assert_mount_snapshot(address: SocketAddr, cap: &str) {
    let snapshot = restart::binary_snapshot(address).await;
    assert_eq!(snapshot["restart_pending"], false);
    assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], cap);
    assert_eq!(
        snapshot["prompts"],
        json!({"voice":"saved voice\n","runner":"admitted runner"})
    );
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
fn assert_mount_lifecycle(path: &Path, restart: bool) {
    let rows = trace(path);
    let lifecycle: Vec<_> = rows
        .iter()
        .filter_map(|row| row["event"].as_str())
        .filter(|event| {
            matches!(
                *event,
                "bridge.ready" | "health.released" | "screen.released" | "settings.reexec_attempt"
            )
        })
        .collect();
    let released = ["bridge.ready", "health.released", "screen.released"];
    let mut expected = released.to_vec();
    if restart {
        expected.push("settings.reexec_attempt");
        expected.extend(released);
    }
    assert_eq!(lifecycle, expected);
    assert_eq!(
        rows.iter()
            .filter(|row| row["event"] == "settings.restart_prepared")
            .count(),
        usize::from(restart)
    );
}

fn settings_startup(fixture: &Fixture) -> echo_config::EffectiveConfig {
    let mut base = config(fixture);
    let home = fixture.directory.path().join("agent-home");
    base.home = Some(echo_config::HomeConfig {
        dir: home.clone(),
        agent_tools: echo_config::AgentTools::default(),
    });
    base.agent.daily_request_cap = 6;
    let overlay = seed_settings(&home);
    echo_config::EffectiveConfig {
        config: overlay.apply_to(&base).unwrap(),
        base,
        overlay,
        warning: None,
        deprecations: Vec::new(),
    }
}

fn seed_settings(home: &Path) -> echo_config::SettingsOverlay {
    std::fs::create_dir_all(home.join("prompts")).unwrap();
    std::fs::write(home.join("prompts/voice.md"), "admitted voice").unwrap();
    std::fs::write(home.join("prompts/runner.md"), "admitted runner").unwrap();
    let overlay = echo_config::SettingsOverlay::from_toml_str("[agent]\ndaily_request_cap = 8\n").unwrap();
    std::fs::write(home.join("settings.toml"), overlay.to_toml_string().unwrap()).unwrap();
    overlay
}
fn retained_settings(host: &mut echo_bridge::bridge_settings::SettingsHost, restart: bool) {
    use echo_screen_contract::settings_v1::LinkStatusV1;
    use echo_screen_server::{SettingsOperation, SettingsReply};
    let SettingsReply::Snapshot(snapshot) = host.transaction(SettingsOperation::Snapshot, LinkStatusV1::Unconfigured)
    else {
        unreachable!("retained host refused snapshot")
    };
    assert_eq!(snapshot.restart_pending, restart);
    let agent = snapshot.settings.agent;
    assert_eq!(agent.daily_request_cap.as_str(), if restart { "3" } else { "8" });
    assert_eq!(snapshot.prompts.voice, "saved voice\n");
    assert_eq!(snapshot.prompts.runner, "admitted runner");
}
pub(super) fn settings_runtime_url(address: SocketAddr, path: &str) -> reqwest::Url {
    let mut url = reqwest::Url::parse("http://127.0.0.1").unwrap();
    url.set_port(Some(address.port())).unwrap();
    url.set_path(path);
    url.set_query(Some("token=synthetic-screen-pair"));
    url
}
async fn settings_runtime_patch(address: SocketAddr, settings: serde_json::Value) -> serde_json::Value {
    let response = reqwest::Client::new()
        .post(settings_runtime_url(address, "/settings/v1"))
        .json(&json!({"version":1,"settings":settings}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    response.json().await.unwrap()
}

async fn settings_runtime_requests(address: SocketAddr, home: &Path) {
    settings_runtime_snapshot(address).await;
    let client = reqwest::Client::new();
    let url = settings_runtime_url(address, "/settings/v1");
    settings_runtime_saves(address, home, &client, &url).await;
}

async fn settings_runtime_snapshot(address: SocketAddr) {
    let client = reqwest::Client::new();
    let mut url = settings_runtime_url(address, "/settings/v1");
    url.set_query(None);
    assert_eq!(
        client.get(url.as_str()).send().await.unwrap().status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    url.set_query(Some("token=synthetic-screen-pair"));
    for _ in 0..2 {
        let snapshot: serde_json::Value = client.get(url.as_str()).send().await.unwrap().json().await.unwrap();
        assert_eq!(snapshot["link_status"], "unconfigured");
        assert_eq!(
            snapshot["prompts"],
            json!({"voice":"admitted voice","runner":"admitted runner"})
        );
        assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], "8");
    }
}

async fn settings_runtime_saves(address: SocketAddr, home: &Path, client: &reqwest::Client, url: &reqwest::Url) {
    assert_eq!(
        settings_runtime_patch(address, json!({"agent":{"daily_request_cap":"8"}})).await,
        json!({"version":1,"restart_pending":false})
    );
    let previous = std::fs::read(home.join("settings.toml")).unwrap();
    let invalid = client
        .post(url.as_str())
        .json(&json!({"version":1,"settings":{"agent":{"max_tool_calls":33}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(std::fs::read(home.join("settings.toml")).unwrap(), previous);
    let prompt = client
        .post(settings_runtime_url(address, "/settings/v1/prompts/voice"))
        .json(&json!({"version":1,"text":"saved voice\n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(prompt.status(), reqwest::StatusCode::OK);
    assert_eq!(
        prompt.json::<serde_json::Value>().await.unwrap(),
        json!({"version":1,"restart_pending":false})
    );
    assert_eq!(
        std::fs::read_to_string(home.join("prompts/voice.md")).unwrap(),
        "saved voice\n"
    );
}

#[tokio::test]
#[ignore = "T3 requires local Python"]
async fn codex_configured_service_missing_binary_refuses_before_device_and_child() {
    let fixture = Fixture::new("chatgpt");
    let mut config = config(&fixture);
    config.codex.binary = Some(fixture.directory.path().join("missing-binary"));
    // Observe the address actually owned by this run rather than a released
    // fixture reservation that another parallel test may have reused.
    config.screen.listen = ([127, 0, 0, 1], 0).into();
    let path = fixture.directory.path().join("configured-trace");
    let observer = Observer::default();
    let prepared = Configured::new(config, path.clone(), ([127, 0, 0, 1], 0).into()).unwrap();
    let result = Box::pin(prepared.execute(
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!() },
        vec![],
        std::future::pending(),
    ))
    .await;
    assert_eq!(result, Err(Error::CodexBinary));
    assert_eq!(observer.commands(), []);
    assert!(!fixture.home.join("launches").exists());
    let rows = trace(&path);
    let screens: Vec<_> = rows.iter().filter(|row| row["event"] == "screen.listening").collect();
    assert_eq!(screens.len(), 1);
    presentation_released(&path, "chatgpt", true);
    assert_eq!(
        trace(&path).iter().filter(|row| row["event"] == "bridge.ready").count(),
        0
    );
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_missing_nominated_key_creates_no_runtime_resources() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    std::fs::remove_file(fixture.root().join("credential")).unwrap();
    let screen = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    screen.set_nonblocking(true).unwrap();
    let path = fixture.root().join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        path,
        text.replace(
            "listen = \"127.0.0.1:0\"",
            &format!("listen = \"{}\"", screen.local_addr().unwrap()),
        ),
    )
    .unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    process.collect(1).await;
    assert_eq!(process.stderr().await, "echo-bridge: authorization\n");
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert!(!fixture.root().join("trace").exists());
    super::voice_entry::assert_no_dial(&fixture.satellite).await;
    assert_eq!(fixture.refreshes(), 0);
    fixture.assert_unadmitted();
    assert_eq!(screen.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_health_bind_failure_releases_only_acquired_screen() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut process = Process::spawn(&mut fixture.command_with_health(occupied.local_addr().unwrap()));
    process.collect(1).await;
    assert_eq!(process.stderr().await, "echo-bridge: health\n");
    assert!(process.lines.next_line().await.unwrap().is_none());
    super::voice_entry::assert_no_dial(&fixture.satellite).await;
    assert_eq!(fixture.refreshes(), 0);
    fixture.assert_unadmitted();
    let rows = trace(&fixture.root().join("trace"));
    let listeners: Vec<_> = rows
        .iter()
        .filter(|row| {
            matches!(
                row["event"].as_str(),
                Some("screen.released" | "health.released" | "bridge.started")
            )
        })
        .collect();
    assert_eq!(listeners.len(), 1);
    let released = listeners[0];
    assert_eq!(released["event"], "screen.released");
    assert_eq!(released["provider_auth_mode"], "chatgpt");
    assert_eq!(released.as_object().unwrap().len(), 4);
    assert_eq!(released["dropped_clients"], 0);
    assert!(released["elapsed_ms"].is_u64());
    // The refused health listener belongs to this test and remains live.
    let client = tokio::net::TcpStream::connect(occupied.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = occupied.accept().await.unwrap();
    assert_eq!(client.local_addr().unwrap(), server.peer_addr().unwrap());
}
