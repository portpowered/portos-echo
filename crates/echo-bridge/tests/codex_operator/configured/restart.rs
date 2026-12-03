//! T3: configured recovery and delivered CLI replacement through paired HTTP.
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
use super::super::fixture::embedded_voice::EmbeddedVoice;
use super::*;
use echo_bridge::bridge_voice::RuntimeCompletion;

#[tokio::test]
#[ignore = "T3 requires local Python"]
async fn t3_settings_configured_recovery_keeps_pending_edits_and_old_active_config() {
    let fixture = Fixture::new("chatgpt");
    let startup = settings_startup(&fixture);
    let home = startup.config.home.as_ref().unwrap().dir.clone();
    let path = fixture.directory.path().join("runtime-trace");
    let mut configured = Configured::from_effective(startup, path.clone(), ([127, 0, 0, 1], 0).into()).unwrap();
    let first = generation(&fixture, &path, &mut configured, None).await;
    assert!(first.restart_requested);
    std::fs::remove_file(fixture.home.join("peer-port")).unwrap();
    let mut host = first.settings.unwrap();
    configured.replacement_failed(&mut host).unwrap();
    // Recovery must not reopen any of these as a new startup configuration.
    std::fs::write(fixture.directory.path().join("bridge.toml"), "invalid").unwrap();
    std::fs::write(home.join("settings.toml"), "invalid").unwrap();
    std::fs::write(home.join("prompts/voice.md"), " \n").unwrap();
    let second = generation(&fixture, &path, &mut configured, Some(host)).await;
    assert!(!second.restart_requested);
    let mut host = second.settings.unwrap();
    retained_settings(&mut host, true);
    let rows = trace(&path);
    for (event, count) in [
        ("bridge.ready", 2),
        ("settings.restart_prepared", 1),
        ("settings.reexec_failed", 1),
        ("settings.restart_recovered", 1),
        ("settings.ignored", 0),
    ] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), count);
    }
    assert_eq!(std::fs::read_to_string(home.join("settings.toml")).unwrap(), "invalid");
    assert_eq!(std::fs::read_to_string(home.join("prompts/voice.md")).unwrap(), " \n");
}

async fn generation(
    fixture: &Fixture,
    path: &Path,
    configured: &mut Configured,
    retained: Option<Box<echo_bridge::bridge_settings::SettingsHost>>,
) -> RuntimeCompletion {
    let recovering = retained.is_some();
    let observer = Observer::default();
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = configured.execute_generation(
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!("idle creates no peer") },
        vec![],
        async { stopping.await.unwrap() },
        retained,
    );
    let inspect = inspect(fixture, path, recovering, stop);
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(
        observer.commands(),
        [Command::Connect, Command::Capture, Command::Probe, Command::Close]
    );
    super::super::host::released(fixture).await;
    result.unwrap()
}

async fn inspect(fixture: &Fixture, path: &Path, recovering: bool, stop: tokio::sync::oneshot::Sender<()>) {
    let _control = fixture.control().await;
    let address = screen_address(path, usize::from(recovering)).await;
    let mut stream = bridge_wire_screen::stream(&address.to_string()).await;
    let expected = if recovering {
        json!({"state":"error","relink":false,"message":"Could not restart bridge; saved settings remain pending"})
    } else {
        json!({"state":"ready","message":"Echo Live ready"})
    };
    while bridge_wire_screen::state(&mut stream).await != expected {}
    if recovering {
        recovered_surface(address).await;
        stop.send(()).unwrap();
    } else {
        let home = fixture.directory.path().join("agent-home");
        settings_runtime_requests(address, &home).await;
        assert_eq!(
            settings_runtime_patch(address, json!({"agent":{"daily_request_cap":"3"}})).await,
            json!({"version":1,"restart_pending":true})
        );
        assert_eq!(
            bridge_wire_screen::state(&mut stream).await,
            json!({"state":"ready","message":"Restarting bridge..."})
        );
    }
}

async fn recovered_surface(address: SocketAddr) {
    let value: Value = reqwest::Client::new()
        .get(settings_runtime_url(address, "/settings/v1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(value["restart_pending"], true);
    assert_eq!(value["settings"]["agent"]["daily_request_cap"], "3");
    assert_eq!(value["prompts"]["voice"], "saved voice\n");
    assert_eq!(value["prompts"]["runner"], "admitted runner");
    assert_eq!(
        value["warnings"],
        json!(["Could not restart bridge; saved settings remain pending"])
    );
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_settings_binary_idle_save_execs_same_image_argv_and_held_stdin_once() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let text = add_binary_home(fixture.root());
    let mut process = Process::spawn(&mut fixture.command());
    let pid = process.child.id().unwrap();
    let original = process_identity(pid);
    let mut satellite = embedded_ready(&fixture, &mut process).await;
    fixture.assert_owned();
    let trace_path = fixture.root().join("trace");
    let address = screen_address(&trace_path, 0).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await["message"],
        "Echo Live ready"
    );
    assert_eq!(binary_snapshot(address).await["restart_pending"], false);
    assert_eq!(
        settings_runtime_patch(address, json!({"voice":{"session_listen_seconds":4}})).await,
        json!({"version":1,"restart_pending":true})
    );
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await["message"],
        "Restarting bridge..."
    );
    let replacement = embedded_ready(&fixture, &mut process).await;
    fixture.assert_owned();
    assert_eq!(process.child.id(), Some(pid));
    assert_eq!(process_identity(pid), original);
    let mut remainder = vec![];
    tokio::time::timeout(OBSERVATION_TIMEOUT, satellite.read_to_end(&mut remainder))
        .await
        .unwrap()
        .unwrap();
    super::super::voice_entry::screen_ended(&mut screen).await;
    let value = binary_snapshot(screen_address(&trace_path, 1).await).await;
    assert_eq!(value["restart_pending"], false);
    assert_eq!(value["settings"]["voice"]["session_listen_seconds"], 4);
    assert_eq!(
        std::fs::read_to_string(fixture.root().join("bridge.toml")).unwrap(),
        text
    );
    let saved = fixture.root().join("agent-home/settings.toml");
    assert_eq!(
        std::fs::read_to_string(&saved).unwrap(),
        "[voice]\nsession_listen_seconds = 4\n"
    );
    owner_only(&saved);
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    fixture.assert_released();
    assert_idle_restart_trace(&trace_path);
    drop(replacement);
}

pub(super) async fn binary_finished(fixture: &Fixture, process: &mut Process) {
    drop(process.input.take());
    process.collect(0).await;
    assert_eq!(process.stderr().await, "");
    super::super::host::released(fixture).await;
    assert_idle_restart_trace(&fixture.directory.path().join("trace"));
    assert_eq!(
        std::fs::read_to_string(fixture.home.join("launches")).unwrap(),
        "started\nstarted\n"
    );
}

fn assert_idle_restart_trace(path: &Path) {
    let rows = trace(path);
    assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 2);
    assert_eq!(
        rows.iter()
            .filter(|row| row["event"] == "settings.restart_prepared")
            .count(),
        1
    );
}

pub(super) fn process_identity(pid: u32) -> (PathBuf, Vec<u8>, PathBuf) {
    let root = PathBuf::from(format!("/proc/{pid}"));
    (
        std::fs::read_link(root.join("exe")).unwrap(),
        std::fs::read(root.join("cmdline")).unwrap(),
        std::fs::read_link(root.join("fd/0")).unwrap(),
    )
}

pub(super) fn owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

pub(super) async fn binary_ready(listener: &tokio::net::TcpListener, process: &mut Process) -> tokio::net::TcpStream {
    let accepted = tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::select! {
            accepted = listener.accept() => accepted.map(|(stream, _)| stream).map_err(|error| error.to_string()),
            status = process.child.wait() => Err(format!("bridge exited before device admission: {status:?}; {}", process.stderr().await)),
        }
    }).await.unwrap();
    let mut satellite = accepted.unwrap();
    finish_registration(&mut satellite, process).await;
    satellite
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
pub(super) async fn embedded_ready(fixture: &EmbeddedVoice, process: &mut Process) -> tokio::net::TcpStream {
    let mut satellite = fixture.ready_socket(process).await;
    tokio::time::timeout(Duration::from_secs(5), finish_registration(&mut satellite, process))
        .await
        .unwrap_or_else(|_| panic!("embedded settings registration stalled: {:?}", fixture.trace_events()));
    satellite
}

async fn finish_registration(satellite: &mut tokio::net::TcpStream, process: &mut Process) {
    assert_eq!(bridge_short::read(satellite).await.0["type"], "run-satellite");
    assert_eq!(bridge_short::read(satellite).await.0["type"], "describe");
    bridge_short::send(satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
    assert_eq!(process.line().await, r#"{"event":"bridge.ready"}"#);
}

pub(super) async fn binary_snapshot(address: SocketAddr) -> Value {
    reqwest::Client::new()
        .get(settings_runtime_url(address, "/settings/v1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

// Remove execute permission only from this case's private copy, after the OS
// has admitted it. /proc/self/exe then reaches the real failing exec syscall.
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_settings_binary_failed_exec_remounts_pending_surface_without_retry() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    add_binary_home(fixture.root());
    let executable = fixture.root().join("echo-bridge");
    std::fs::copy(env!("CARGO_BIN_EXE_echo-bridge"), &executable).unwrap();
    let mut command = fixture.command_from(&executable);
    let mut process = Process::spawn(&mut command);
    let pid = process.child.id().unwrap();
    let original = process_identity(pid);
    let satellite = embedded_ready(&fixture, &mut process).await;
    let trace_path = fixture.root().join("trace");
    let address = screen_address(&trace_path, 0).await;
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        settings_runtime_patch(address, json!({"voice":{"session_listen_seconds":4}})).await,
        json!({"version":1,"restart_pending":true})
    );
    let recovery = embedded_ready(&fixture, &mut process).await;
    fixture.assert_owned();
    assert_eq!(process_identity(pid), original);
    let address = screen_address(&trace_path, 1).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"error","relink":false,
            "message":"Could not restart bridge; saved settings remain pending"})
    );
    binary_pending_surface(fixture.root(), address).await;
    binary_failed_trace(&trace_path);
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let replacement = binary_retry(&fixture, address, &mut process).await;
    assert_eq!(process_identity(pid), original);
    drop(process.input.take());
    process.collect(0).await;
    assert_eq!(process.stderr().await, "");
    fixture.assert_released();
    binary_retry_trace(&trace_path);
    drop((satellite, recovery, replacement));
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn binary_retry(fixture: &EmbeddedVoice, address: SocketAddr, process: &mut Process) -> tokio::net::TcpStream {
    assert_eq!(
        settings_runtime_patch(address, json!({"agent":{"daily_request_cap":"3"}})).await,
        json!({"version":1,"restart_pending":true})
    );
    let replacement = embedded_ready(fixture, process).await;
    fixture.assert_owned();
    let snapshot = binary_snapshot(screen_address(&fixture.root().join("trace"), 2).await).await;
    assert_eq!(snapshot["restart_pending"], false);
    assert_eq!(snapshot["warnings"], json!([]));
    assert_eq!(snapshot["settings"]["voice"]["session_listen_seconds"], 4);
    assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], "3");
    assert_eq!(snapshot["prompts"]["voice"], "accepted after failed exec\n");
    let path = fixture.root().join("agent-home/settings.toml");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "[agent]\ndaily_request_cap = 3\n\n[voice]\nsession_listen_seconds = 4\n"
    );
    owner_only(&path);
    replacement
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
fn binary_retry_trace(path: &Path) {
    let rows = trace(path);
    for (event, count) in [
        ("bridge.ready", 3),
        ("settings.restart_prepared", 2),
        ("settings.reexec_attempt", 2),
        ("settings.reexec_pending", 2),
        ("settings.reexec_failed", 1),
        ("settings.restart_recovered", 1),
    ] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), count);
    }
}

pub(super) fn binary_home(fixture: &Fixture, port: u16) {
    super::super::voice_entry::configure(fixture, port);
    add_binary_home(fixture.directory.path());
}

pub(super) fn add_binary_home(root: &Path) -> String {
    let base = root.join("bridge.toml");
    let home = root.join("agent-home");
    let text = format!(
        "{}\n[home]\ndir='{}'\n",
        std::fs::read_to_string(&base).unwrap(),
        home.display()
    );
    std::fs::write(base, &text).unwrap();
    text
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
async fn binary_pending_surface(root: &Path, address: SocketAddr) {
    for _ in 0..2 {
        let snapshot = binary_snapshot(address).await;
        assert_eq!(snapshot["restart_pending"], true);
        assert_eq!(snapshot["settings"]["voice"]["session_listen_seconds"], 4);
        assert_eq!(
            snapshot["warnings"],
            json!(["Could not restart bridge; saved settings remain pending"])
        );
    }
    let saved = reqwest::Client::new()
        .post(settings_runtime_url(address, "/settings/v1/prompts/voice"))
        .json(&json!({"version":1,"text":"accepted after failed exec\n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(saved.status(), reqwest::StatusCode::OK);
    assert_eq!(
        saved.json::<Value>().await.unwrap(),
        json!({"version":1,"restart_pending":false})
    );
    let home = root.join("agent-home");
    assert_eq!(
        std::fs::read_to_string(home.join("prompts/voice.md")).unwrap(),
        "accepted after failed exec\n"
    );
    let path = home.join("settings.toml");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "[voice]\nsession_listen_seconds = 4\n"
    );
    owner_only(&path);
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
fn binary_failed_trace(path: &Path) {
    let rows = trace(path);
    for (event, count) in [
        ("bridge.ready", 2),
        ("settings.restart_prepared", 1),
        ("settings.reexec_attempt", 1),
        ("settings.reexec_pending", 1),
        ("settings.reexec_failed", 1),
        ("settings.restart_recovered", 1),
    ] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), count);
    }
}
