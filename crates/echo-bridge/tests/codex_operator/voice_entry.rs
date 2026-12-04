//! T3: prebuilt executable selects Codex before loopback Wyoming readiness.
use super::*;
#[cfg(target_os = "linux")]
use fixture::embedded_voice::{EmbeddedVoice, chatgpt_auth};
#[cfg(target_os = "linux")]
use tokio::net::TcpListener;
#[cfg(target_os = "linux")]
mod auth_mode_isolation;
#[cfg(target_os = "linux")]
mod idle_cpu;
#[cfg(target_os = "linux")]
mod kill_switch;
#[cfg(target_os = "linux")]
mod last_good;
#[cfg(target_os = "linux")]
mod portos_freshness;
#[cfg(target_os = "linux")]
mod trace_rotation;

pub(super) fn configure_root(root: &Path, port: u16) {
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let start = text.find("[[mcp.server]]").unwrap();
    let end = text[start..].find("[screen]").unwrap() + start;
    let text = format!("{}[mcp]\nserver = []\n\n{}", &text[..start], &text[end..])
        .replace("wyoming_port = 16700", &format!("wyoming_port = {port}"));
    std::fs::write(path, text).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_authenticates_before_ready_and_releases_home_after_eof() {
    use echo_config::LiveMode;
    for (mode, name, failsafe) in [(LiveMode::Chatgpt, "chatgpt", 605), (LiveMode::ApiKey, "api_key", 65)] {
        let fixture = EmbeddedVoice::new(mode).await;
        if mode == LiveMode::ApiKey {
            let path = fixture.root().join("bridge.toml");
            let text = std::fs::read_to_string(&path)
                .unwrap()
                .replace("session_max_seconds = 600", "session_max_seconds = 60");
            std::fs::write(path, text).unwrap();
        } else {
            std::fs::create_dir(fixture.root().join("credential")).unwrap();
        }
        let mut process = Process::spawn(&mut fixture.command());
        let mut satellite = fixture.ready_socket(&mut process).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            assert_eq!(
                fixture::registration(&mut satellite).await,
                json!({"hassmic_failsafe_seconds":failsafe})
            );
            assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
            bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
            assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
        })
        .await
        .map_err(|_| format!("embedded {name} registration stalled: {:?}", fixture.trace_events()))
        .unwrap();
        fixture.assert_owned();
        let path = fixture.root().join("trace");
        presentation_owned(&path);
        let address = screen_address(&path, 0).await;
        let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
        assert_eq!(
            bridge_wire_screen::state(&mut screen).await,
            json!({"state":"ready","message":"Echo Live ready"})
        );
        drop(process.input.take());
        process.collect(0).await;
        assert_eq!(process.stderr().await, "");
        assert!(process.lines.next_line().await.unwrap().is_none());
        assert_eq!(satellite.read(&mut [0]).await.unwrap(), 0);
        screen_ended(&mut screen).await;
        let rows = trace(&path);
        assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 1);
        assert_eq!(rows.iter().filter(|row| row["event"] == "live.connected").count(), 0);
        assert_eq!(rows.iter().filter(|row| row["event"] == "run.started").count(), 0);
        fixture.assert_released();
        super::presentation_released(&path, name, true);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_requires_home_and_readable_ca_before_dialing_wyoming() {
    for (missing, expected) in [
        ("home", "echo-bridge: codex.home: required for Codex runtime\n"),
        ("ca_file", "echo-bridge: codex.ca_file: unavailable\n"),
    ] {
        let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
        let path = fixture.root().join("bridge.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let text = if missing == "home" {
            text.lines()
                .filter(|line| !line.starts_with("home ="))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            format!("{text}\nca_file = '{}'\n", fixture.root().join("absent.pem").display())
        };
        std::fs::write(path, text).unwrap();
        let mut process = Process::spawn(&mut fixture.operator_command(&[
            "--config",
            "bridge.toml",
            "--trace",
            "trace",
            "--health-listen",
            "127.0.0.1:0",
        ]));
        process.collect(2).await;
        assert_eq!(process.stderr().await, expected);
        assert!(process.lines.next_line().await.unwrap().is_none());
        process.assert_collected();
        assert_no_dial(&fixture.satellite).await;
        assert_eq!(fixture.refreshes(), 0);
        fixture.assert_released();
        assert_eq!(
            fixture
                .trace_events()
                .iter()
                .filter(|event| **event == "bridge.ready")
                .count(),
            0
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_screen_events_require_the_pairing_token() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let mut process = Process::spawn(&mut fixture.command());
    let _satellite = admitted(&fixture, &mut process).await;
    let address = screen_address(&fixture.root().join("trace"), 0).await.to_string();
    for url in ["/events", "/events?token=wrong"] {
        let response = health(&address, "GET", url).await;
        assert!(
            response.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{url}: {response}"
        );
        assert_eq!(response.split_once("\r\n\r\n").unwrap().1, "");
    }
    let mut screen = bridge_wire_screen::stream(&address).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"ready","message":"Echo Live ready"})
    );
    completed(&mut process, 0, "").await;
    screen_ended(&mut screen).await;
    fixture.assert_released();
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_signed_out_shows_relink_without_device_admission() {
    rejected_account(None, 0).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_invalid_account_relinks_and_recovers_on_explicit_restart() {
    rejected_account(Some(b"malformed synthetic store"), 0).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_expired_account_relinks_and_recovers_on_explicit_restart() {
    // The recorded release performs two refresh requests on an expired store.
    rejected_account(Some(&chatgpt_auth(true)), 2).await;
}

#[cfg(target_os = "linux")]
async fn rejected_account(auth: Option<&[u8]>, refreshes: usize) {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    fixture.replace_auth(auth);
    let path = fixture.root().join("trace");
    let mut process = Process::spawn(&mut fixture.command());
    let address = wait_for_screen(&path, &mut process).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    relink(&mut screen).await;
    assert!(process.child.try_wait().unwrap().is_none());
    assert_no_dial(&fixture.satellite).await;
    fixture.assert_auth(auth);
    completed(&mut process, 1, "echo-bridge: authorization\n").await;
    fixture.assert_auth(auth);
    super::presentation_released(&path, "chatgpt", true);
    screen_ended(&mut screen).await;
    rejected_trace(&path);
    assert_eq!(fixture.refreshes(), refreshes);
    recover(&fixture, &path).await;
    assert_eq!(fixture.refreshes(), refreshes);
}

#[cfg(target_os = "linux")]
async fn wait_for_screen(path: &Path, process: &mut Process) -> SocketAddr {
    tokio::select! {
        address = screen_address(path, 0) => Ok(address),
        status = process.child.wait() => {
            Err(format!("bridge exited before screen admission: {status:?}; {}", process.stderr().await))
        }
    }
    .unwrap()
}

#[cfg(target_os = "linux")]
fn rejected_trace(path: &Path) {
    let rows = trace(path);
    for event in [
        "bridge.ready",
        "live.connected",
        "live.created",
        "mic.completed",
        "reply.played",
    ] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), 0);
    }
    let serialized = serde_json::to_string(&rows).unwrap();
    for private in [
        "synthetic private error",
        "synthetic-provider-private-detail",
        "invalid_grant",
        "invalid_token",
    ] {
        assert!(!serialized.contains(private));
    }
    assert_eq!(
        rows.iter().filter(|row| row["event"] == "auth.relink_required").count(),
        1
    );
}

#[cfg(target_os = "linux")]
pub(super) async fn screen_ended(screen: &mut Lines<BufReader<tokio::net::TcpStream>>) {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        // HTTP chunk/SSE separators may remain after the last parsed frame.
        while let Some(line) = screen.next_line().await.unwrap() {
            assert!(!line.starts_with("data: "), "unexpected screen frame: {line}");
        }
    })
    .await
    .unwrap();
}

#[cfg(target_os = "linux")]
async fn relink(screen: &mut Lines<BufReader<tokio::net::TcpStream>>) {
    loop {
        let state = bridge_wire_screen::state(screen).await;
        if state["state"] == "error" {
            assert_eq!(
                state,
                json!({"state":"error", "relink":true,
                "message":"Run echo-bridge signin with your config, then restart the bridge."})
            );
            break;
        }
        assert_eq!(state["state"], "ready");
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn assert_no_dial(listener: &TcpListener) {
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
}

#[cfg(target_os = "linux")]
async fn completed(process: &mut Process, code: i32, stderr: &str) {
    drop(process.input.take());
    process.collect(code).await;
    assert_eq!(process.stderr().await, stderr);
    assert!(process.lines.next_line().await.unwrap().is_none());
}

#[cfg(target_os = "linux")]
async fn recover(fixture: &EmbeddedVoice, path: &Path) {
    fixture.restore_auth();
    std::fs::remove_file(path).unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    let _satellite = admitted(fixture, &mut process).await;
    fixture.assert_owned();
    let address = screen_address(path, 0).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"ready", "message":"Echo Live ready"})
    );
    completed(&mut process, 0, "").await;
    fixture.assert_released();
    super::presentation_released(path, "chatgpt", true);
    screen_ended(&mut screen).await;
}

#[cfg(target_os = "linux")]
async fn admitted(fixture: &EmbeddedVoice, process: &mut Process) -> tokio::net::TcpStream {
    let mut satellite = fixture.ready_socket(process).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "run-satellite");
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
        bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
        assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
    })
    .await
    .map_err(|_| format!("embedded recovery registration stalled: {:?}", fixture.trace_events()))
    .unwrap();
    satellite
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_epoch_without_sim_clock_refuses_before_device_admission() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let mut process = Process::spawn(fixture.command().args(["--sim-epoch", "1800000000"]));
    process.collect(2).await;
    assert_eq!(process.stderr().await, "echo-bridge: invalid input\n");
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert!(!fixture.root().join("trace").exists());
    fixture.assert_released();
    assert_no_dial(&fixture.satellite).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_local_routes_require_isolation_before_admission() {
    use echo_config::LiveMode;
    for (mode, search) in [
        (LiveMode::Chatgpt, None),
        (LiveMode::ApiKey, Some("live")),
        (LiveMode::ApiKey, Some("cached")),
        (LiveMode::Chatgpt, Some("disabled")),
    ] {
        let fixture = EmbeddedVoice::new(mode).await;
        let model = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model_origin = super::fixture::embedded_voice::loopback_origin(model.local_addr().unwrap().port());
        if let Some(search) = search {
            let path = fixture.root().join("bridge.toml");
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(
                path,
                text.replace("\n[codex]\n", &format!("\n[codex]\nweb_search='{search}'\n")),
            )
            .unwrap();
        }
        refuses_mismatched_proxy(&fixture, &model_origin).await;
        let mut command = fixture.command_with_model(&model_origin);
        command
            .env("OPENAI_API_KEY", "synthetic-inherited-key")
            .arg("--sim-clock");
        let mut process = Process::spawn(&mut command);
        let _satellite = admitted(&fixture, &mut process).await;
        fixture.assert_owned();
        advance_clock(&mut process).await;
        completed(&mut process, 0, "").await;
        assert_no_dial(&model).await;
        assert_eq!(fixture.refreshes(), 0);
        fixture.assert_released();
        super::presentation_released(
            &fixture.root().join("trace"),
            if mode == LiveMode::Chatgpt {
                "chatgpt"
            } else {
                "api_key"
            },
            true,
        );
    }
}

#[cfg(target_os = "linux")]
async fn refuses_mismatched_proxy(fixture: &EmbeddedVoice, model: &str) {
    let mut command = fixture.command_with_model(model);
    command.env("HTTP_PROXY", "http://127.0.0.1:1");
    let mut process = Process::spawn(&mut command);
    process.collect(2).await;
    assert_eq!(process.stderr().await, "echo-bridge: invalid input\n");
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert_no_dial(&fixture.satellite).await;
    assert_eq!(fixture.refreshes(), 0);
    fixture.assert_unadmitted();
    let path = fixture.root().join("trace");
    if path.exists() {
        assert!(trace(&path).iter().all(|row| row["event"] != "bridge.ready"));
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(target_os = "linux")]
async fn advance_clock(process: &mut Process) {
    process
        .input
        .as_mut()
        .unwrap()
        .write_all(b"{\"action\":\"advance_clock\",\"milliseconds\":1000}\n")
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&process.line().await).unwrap(),
        json!({"event":"bridge.clock_advanced", "milliseconds":1000})
    );
}
