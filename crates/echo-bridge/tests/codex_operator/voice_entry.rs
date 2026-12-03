//! T3: prebuilt executable selects Codex before loopback Wyoming readiness.
use super::*;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
use fixture::embedded_voice::{EmbeddedVoice, chatgpt_auth};
use tokio::net::TcpListener;
mod auth_mode_isolation;
mod last_good;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
mod portos_freshness;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
mod trace_rotation;

pub(super) fn configure(fixture: &Fixture, port: u16) {
    configure_root(fixture.directory.path(), port);
}

pub(super) fn configure_root(root: &Path, port: u16) {
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let start = text.find("[[mcp.server]]").unwrap();
    let end = text[start..].find("[screen]").unwrap() + start;
    let text = format!("{}[mcp]\nserver = []\n\n{}", &text[..start], &text[end..])
        .replace("wyoming_port = 16700", &format!("wyoming_port = {port}"));
    std::fs::write(path, text).unwrap();
}

pub(super) fn command(fixture: &Fixture) -> Command {
    bridge_wire_auth::command(
        fixture.directory.path(),
        &[
            "--config",
            "bridge.toml",
            "--trace",
            "trace",
            "--health-listen",
            "127.0.0.1:0",
        ],
    )
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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
        .unwrap_or_else(|_| panic!("embedded {name} registration stalled: {:?}", fixture.trace_events()));
        fixture.assert_owned();
        drop(process.input.take());
        process.collect(0).await;
        assert_eq!(process.stderr().await, "");
        assert!(process.lines.next_line().await.unwrap().is_none());
        let path = fixture.root().join("trace");
        let rows = trace(&path);
        assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 1);
        assert_eq!(rows.iter().filter(|row| row["event"] == "live.connected").count(), 0);
        fixture.assert_released();
        super::presentation_released(&path, name, true);
    }
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_voice_entry_binary_missing_configuration_never_dials_wyoming() {
    for missing in ["binary", "home"] {
        let fixture = Fixture::new("chatgpt");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        configure(&fixture, listener.local_addr().unwrap().port());
        let path = fixture.directory.path().join("bridge.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let text = if missing == "binary" {
            text.replace(
                &fixture.binary.display().to_string(),
                &fixture.directory.path().join("missing-binary").display().to_string(),
            )
        } else {
            text.lines()
                .filter(|line| !line.starts_with("home ="))
                .collect::<Vec<_>>()
                .join("\n")
        };
        std::fs::write(path, text).unwrap();
        let mut process = Process::spawn(&mut command(&fixture));
        process.collect(2).await;
        assert_eq!(
            process.stderr().await,
            if missing == "binary" {
                "echo-bridge: codex.binary: unavailable\n"
            } else {
                "echo-bridge: codex.home: required for Codex runtime\n"
            }
        );
        assert!(process.lines.next_line().await.unwrap().is_none());
        assert!(!fixture.home.join("launches").exists());
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
        // The collected executable exclusively owns any listeners it acquired.
        assert_eq!(process.child.id(), None);
        assert_eq!(
            trace_if_present(&fixture.directory.path().join("trace"))
                .iter()
                .filter(|row| row["event"] == "bridge.ready")
                .count(),
            0
        );
    }
}

fn trace_if_present(path: &Path) -> Vec<Value> {
    if path.exists() { trace(path) } else { vec![] }
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_signed_out_shows_relink_without_device_admission() {
    rejected_account(None, 0).await;
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_invalid_account_relinks_and_recovers_on_explicit_restart() {
    rejected_account(Some(b"malformed synthetic store"), 0).await;
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_expired_account_relinks_and_recovers_on_explicit_restart() {
    // The recorded release performs two refresh requests on an expired store.
    rejected_account(Some(&chatgpt_auth(true)), 2).await;
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn wait_for_screen(path: &Path, process: &mut Process) -> SocketAddr {
    tokio::select! {
        address = screen_address(path, 0) => Ok(address),
        status = process.child.wait() => {
            Err(format!("bridge exited before screen admission: {status:?}; {}", process.stderr().await))
        }
    }
    .unwrap()
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn assert_no_dial(listener: &TcpListener) {
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn completed(process: &mut Process, code: i32, stderr: &str) {
    drop(process.input.take());
    process.collect(code).await;
    assert_eq!(process.stderr().await, stderr);
    assert!(process.lines.next_line().await.unwrap().is_none());
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn admitted(fixture: &EmbeddedVoice, process: &mut Process) -> tokio::net::TcpStream {
    let mut satellite = fixture.ready_socket(process).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "run-satellite");
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
        bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
        assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
    })
    .await
    .unwrap_or_else(|_| panic!("embedded recovery registration stalled: {:?}", fixture.trace_events()));
    satellite
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_voice_entry_binary_epoch_without_sim_clock_never_falls_back_to_legacy() {
    let fixture = Fixture::new("chatgpt");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    configure(&fixture, listener.local_addr().unwrap().port());
    let mut command = command(&fixture);
    command.args([
        "--live-loopback",
        "http://127.0.0.1:1",
        "--model-loopback",
        "http://127.0.0.1:1",
        "--sim-epoch",
        "1800000000",
    ]);
    let mut process = Process::spawn(&mut command);
    process.collect(2).await;
    assert_eq!(process.stderr().await, "echo-bridge: invalid input\n");
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert!(!fixture.directory.path().join("trace").exists());
    assert!(!fixture.home.join("launches").exists());
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
}

fn routing(fixture: &Fixture) -> Value {
    serde_json::from_slice(&std::fs::read(fixture.home.join("routing.json")).unwrap()).unwrap()
}

fn assert_local_routes(observed: &Value, live: &str, model: &str, search: &str) {
    let mut expected = json!({
        "model_provider":"local",
        "model_providers.local":{"name":"local", "base_url":format!("{model}/v1"),
            "wire_api":"responses", "requires_openai_auth":true,
            "supports_standalone_web_search":true,
            "experimental_bearer_token":"dummy-local-only"},
        "experimental_realtime_webrtc_call_base_url":format!("{live}/backend-api/codex"),
        "experimental_realtime_ws_base_url":format!("{live}/v1"),
        "features.skip_host_skill_discovery":true, "web_search":search,
        "features.code_mode.direct_only_tool_namespaces":
            if search == "disabled" { json!(["functions"]) } else { json!(["web","functions"]) },
        "mcp_servers":{}, "cli_auth_credentials_store":"file"
    });
    for key in [
        "features.plugins",
        "features.recommended_plugins",
        "features.remote_models",
        "features.apps",
        "features.remote_control",
        "features.skill_search",
        "cloud.skills.enabled",
        "analytics.enabled",
        "feedback.enabled",
        "features.multi_agent",
        "features.multi_agent_v2",
        "features.goals",
        "tools.experimental_request_user_input.enabled",
        "features.shell_tool",
        "features.unified_exec",
        "tools.update_plan.enabled",
        "check_for_update_on_startup",
    ] {
        expected[key] = json!(false);
    }
    assert_eq!(observed["config"], expected);
    let mut proxy = json!({"NO_PROXY":"127.0.0.1", "no_proxy":"127.0.0.1",
        "CODEX_REFRESH_TOKEN_URL_OVERRIDE":format!("{live}/token")});
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        proxy[key] = json!(live);
    }
    assert_eq!(observed["proxy"], proxy);
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_voice_entry_binary_local_routes_reach_only_owned_child_before_ready() {
    let inherited = std::env::var_os("HTTP_PROXY");
    for (mode, search) in [
        ("chatgpt", None),
        ("api_key", Some("live")),
        ("api_key", Some("cached")),
        ("chatgpt", Some("disabled")),
    ] {
        let fixture = Fixture::new(mode);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_port = live_listener.local_addr().unwrap().port();
        let model_port = model_listener.local_addr().unwrap().port();
        let live = format!("http://127.0.0.1:{live_port}"); // lint-rules: allow-literal allocated loopback fake origin
        let model = format!("http://127.0.0.1:{model_port}"); // lint-rules: allow-literal allocated loopback fake origin
        configure_routes(
            &fixture,
            listener.local_addr().unwrap().port(),
            &live,
            mode == "api_key",
            search,
        );
        let mut command = command(&fixture);
        command.args(["--live-loopback", &live, "--model-loopback", &model]);
        if mode == "api_key" {
            command.arg("--sim-clock");
        }
        command
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("OPENAI_API_KEY", "synthetic-inherited-key");
        let mut process = Process::spawn(&mut command);
        let mut satellite = tokio::time::timeout(OBSERVATION_TIMEOUT, listener.accept())
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_local_routes(&routing(&fixture), &live, &model, search.unwrap_or("live"));
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "run-satellite");
        assert_eq!(bridge_short::read(&mut satellite).await.0["type"], "describe");
        bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
        assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
        if mode == "api_key" {
            advance_clock(&mut process).await;
        }
        drop(process.input.take());
        process.collect(0).await;
        assert_eq!(process.stderr().await, "");
        assert!(process.lines.next_line().await.unwrap().is_none());
        assert_eq!(
            std::fs::read_to_string(fixture.home.join("launches"))
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            ["started"]
        );
        super::host::released(&fixture).await;
        super::presentation_released(&fixture.directory.path().join("trace"), mode, true);
    }
    assert_eq!(std::env::var_os("HTTP_PROXY"), inherited);
}

fn configure_routes(fixture: &Fixture, port: u16, live: &str, api_key: bool, search: Option<&str>) {
    configure(fixture, port);
    let path = fixture.directory.path().join("bridge.toml");
    let mut text = std::fs::read_to_string(&path).unwrap();
    if let Some(search) = search {
        text = text.replace("\n[codex]\n", &format!("\n[codex]\nweb_search='{search}'\n"));
    }
    std::fs::write(path, format!("{text}\n[chatgpt_auth]\ntoken_endpoint='{live}/token'\n")).unwrap();
    if api_key {
        std::fs::write(fixture.directory.path().join("credential"), "synthetic-nominated-key\n").unwrap();
    } else {
        std::fs::create_dir(fixture.directory.path().join("credential")).unwrap();
    }
}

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
