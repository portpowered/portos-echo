//! T3: delivered CLI, controlled stdio account process and paired loopback screen.
use super::*;
mod configured;
mod device;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[path = "fixture/embedded_signin.rs"]
mod embedded_signin;
mod fixture;
mod host;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[path = "voice_entry/idle_probe.rs"]
mod idle_probe;
mod recovery;
mod settings_link;
mod tools;
mod voice_entry;
use fixture::{Fixture, screen_address, signin_screen};
use std::net::SocketAddr;

impl Fixture {
    pub async fn invoke(&self, args: &[&str], code: i32, stdout: &str, stderr: &str) {
        let mut command = bridge_wire_auth::command(self.directory.path(), args);
        command
            .env("OPENAI_API_KEY", "synthetic-inherited-key")
            .env("OPENAI_ACCESS_TOKEN", "synthetic-inherited-token");
        assert_cli(&mut command, code, stdout, stderr).await;
    }
}

async fn assert_cli(command: &mut Command, code: i32, stdout: &str, stderr: &str) {
    let output = tokio::time::timeout(OBSERVATION_TIMEOUT, command.output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(code));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), stdout);
    assert_eq!(String::from_utf8(output.stderr).unwrap(), stderr);
}

fn presentation_owned(path: &Path) {
    assert!(
        trace(path)
            .iter()
            .all(|row| row["event"] != "health.released" && row["event"] != "screen.released")
    );
}

fn presentation_released(path: &Path, mode: &str, screen: bool) {
    let rows = trace(path);
    let receipts: Vec<_> = rows
        .iter()
        .filter(|row| matches!(row["event"].as_str(), Some("health.released" | "screen.released")))
        .collect();
    let expected = if screen {
        vec!["health.released", "screen.released"]
    } else {
        vec!["health.released"]
    };
    assert_eq!(
        receipts
            .iter()
            .map(|row| row["event"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    for receipt in receipts {
        let screen = receipt["event"] == "screen.released";
        assert_eq!(receipt.as_object().unwrap().len(), if screen { 4 } else { 3 });
        if screen {
            assert_eq!(receipt["dropped_clients"], 0);
        }
        assert_eq!(receipt["provider_auth_mode"], mode);
        assert!(receipt["elapsed_ms"].is_u64());
    }
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_operator_signin_screen_matching_completion_and_reopened_status() {
    for browser in [false, true] {
        let fixture = Fixture::new("chatgpt");
        let args = if browser {
            vec!["signin", "--config", "bridge.toml", "--browser"]
        } else {
            vec!["signin", "--config", "bridge.toml"]
        };
        let mut process = Process::spawn(&mut bridge_wire_auth::command(fixture.directory.path(), &args));
        let prompt = if browser {
            assert_eq!(process.line().await, "url: http://127.0.0.1:12345/authorize");
            "url: http://127.0.0.1:12345/authorize\n"
        } else {
            assert_eq!(process.line().await, "code: TEST-CODE");
            assert_eq!(process.line().await, "url: http://127.0.0.1:12345/verify");
            "code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n"
        };
        let mut control = fixture.control().await;
        let mut screen = bridge_wire_screen::stream(&signin_screen(&mut process).await.to_string()).await;
        let state = bridge_wire_screen::state(&mut screen).await;
        assert_eq!(state, json!({"state":"ready", "message":prompt}));
        // The peer has already sent a successful foreign completion. It cannot finish login.
        assert!(process.child.try_wait().unwrap().is_none());
        assert!(!fixture.home.join("auth.json").exists());
        control.write_all(b"success").await.unwrap();
        assert_eq!(process.line().await, "signed in");
        process.collect(0).await;
        assert_eq!(process.stderr().await, "");
        assert!(process.lines.next_line().await.unwrap().is_none());
        voice_entry::screen_ended(&mut screen).await;
        let before = std::fs::read(fixture.home.join("auth.json")).unwrap();
        assert_eq!(before, b"{\"synthetic\":\"local-only\"}\n");
        fixture
            .invoke(
                &["status", "--config", "bridge.toml"],
                0,
                "mode: chatgpt\naccount: ****\nexpires: n/a\n",
                "",
            )
            .await;
        assert_eq!(std::fs::read(fixture.home.join("auth.json")).unwrap(), before);
        assert!(!fixture.directory.path().join("credential").exists());
        // Collection destroys this executable's exclusively owned listeners.
        assert_eq!(process.child.id(), None);
        drop(fixture.owner());
    }
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_operator_failed_completion_and_eof_preserve_auth_and_release_resources() -> Result<(), String> {
    for outcome in ["failure", "eof"] {
        let fixture = Fixture::new("chatgpt");
        std::fs::write(fixture.home.join("auth.json"), b"synthetic prior state").unwrap();
        let mut process = Process::spawn(&mut bridge_wire_auth::command(
            fixture.directory.path(),
            &["signin", "--config", "bridge.toml"],
        ));
        assert_eq!(process.line().await, "code: TEST-CODE");
        assert_eq!(process.line().await, "url: http://127.0.0.1:12345/verify");
        let mut control = fixture.control().await;
        let mut screen = bridge_wire_screen::ScreenEvents::connect(signin_screen(&mut process).await.port()).await;
        assert_eq!(
            screen.next(&format!("{outcome}: waiting for sign-in Ready")).await?,
            Some(json!({"seq":1,"state":{"state":"ready",
                "message":"code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n"}}))
        );
        control.write_all(outcome.as_bytes()).await.unwrap();
        assert_eq!(
            screen.next(&format!("{outcome}: waiting for relink Error")).await?,
            Some(json!({"seq":2,"state":{"state":"error", "relink":true,
                "message":"Run echo-bridge signin with your config, then restart the bridge."}})),
            "{outcome}: relink Error must precede screen EOF"
        );
        assert_eq!(screen.next(&format!("{outcome}: waiting for screen EOF")).await?, None);
        process.collect(1).await;
        assert_eq!(process.stderr().await, "echo-bridge: authorization\n");
        assert!(process.lines.next_line().await.unwrap().is_none());
        assert_eq!(
            std::fs::read(fixture.home.join("auth.json")).unwrap(),
            b"synthetic prior state"
        );
        drop(fixture.owner());
        tokio::time::timeout(OBSERVATION_TIMEOUT, fixture.children_released())
            .await
            .expect("sign-in child exits");
        assert_eq!(process.child.id(), None);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_operator_import_missing_binary_home_exclusion_and_kill_are_safe() {
    let fixture = Fixture::new("chatgpt");
    let path = fixture.directory.path();
    std::fs::write(path.join("source"), "synthetic source bytes").unwrap();
    fixture
        .invoke(
            &["import-codex", "--config", "bridge.toml", "--path", "source"],
            2,
            "",
            "echo-bridge: use signin with the configured Codex home\n",
        )
        .await;
    assert_eq!(std::fs::read(path.join("source")).unwrap(), b"synthetic source bytes");
    assert!(!path.join("credential").exists());
    assert!(!fixture.home.join("peer-pid").exists());
    let owner = fixture.owner();
    fixture
        .invoke(
            &["status", "--config", "bridge.toml"],
            2,
            "",
            "echo-bridge: codex.home: private ownership unavailable\n",
        )
        .await;
    fixture
        .invoke(&["kill", "--config", "bridge.toml"], 0, "kill-switch: on\n", "")
        .await;
    fixture
        .invoke(
            &["kill", "--config", "bridge.toml", "--clear"],
            0,
            "kill-switch: off\n",
            "",
        )
        .await;
    drop(owner);
    let config = path.join("bridge.toml");
    let text = std::fs::read_to_string(&config).unwrap();
    let missing = path.join("absent-binary");
    std::fs::write(
        &config,
        text.replace(&fixture.binary.display().to_string(), &missing.display().to_string()),
    )
    .unwrap();
    fixture
        .invoke(
            &["status", "--config", "bridge.toml"],
            2,
            "",
            "echo-bridge: codex.binary: unavailable\n",
        )
        .await;
    assert!(!fixture.home.join("peer-pid").exists());
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_api_key_status_and_invalid_argv_do_not_acquire_legacy_credentials() {
    let fixture = fixture::embedded_voice::EmbeddedVoice::new(echo_config::LiveMode::ApiKey).await;
    std::fs::remove_file(fixture.root().join("credential")).unwrap();
    let mut status = fixture.operator_command(&["status", "--config", "bridge.toml"]);
    status
        .env("OPENAI_API_KEY", "synthetic-inherited-key")
        .env("OPENAI_ACCESS_TOKEN", "synthetic-inherited-token");
    assert_cli(&mut status, 0, "mode: api-key\naccount: n/a\nexpires: n/a\n", "").await;
    fixture
        .invoke(
            &["signin", "--config", "bridge.toml"],
            1,
            "",
            "echo-bridge: authorization\n",
        )
        .await;
    for args in [
        vec!["signin", "--config", "absent", "--browser", "--browser"],
        vec!["status", "--config", "absent", "--trace", "unused"],
        vec!["import-codex", "--config", "absent"],
    ] {
        fixture.invoke(&args, 2, "", "echo-bridge: invalid input\n").await;
    }
    assert!(!fixture.root().join("credential").exists());
    assert!(!fixture.root().join("codex-home/auth.json").exists());
    fixture.assert_auth(None);
    assert_eq!(fixture.refreshes(), 0);
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and the offline helper"]
async fn codex_operator_required_home_and_offline_cache_miss_fail_before_spawn() {
    let fixture = Fixture::new("chatgpt");
    let path = fixture.directory.path().join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let (without_codex, _) = text.split_once("\n[codex]\n").unwrap();
    std::fs::write(&path, without_codex).unwrap();
    fixture
        .invoke(
            &["status", "--config", "bridge.toml"],
            2,
            "",
            "echo-bridge: codex.home: required for Codex runtime\n",
        )
        .await;
    let binary_line = format!("binary = '{}'\n", fixture.binary.display());
    std::fs::write(&path, text.replace(&binary_line, "")).unwrap();
    let output = tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        bridge_wire_auth::command(fixture.directory.path(), &["status", "--config", "bridge.toml"])
            .env("ECHO_CODEX_CACHE_DIR", fixture.directory.path().join("empty-cache"))
            .env("ECHO_CODEX_OFFLINE", "0")
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"echo-bridge: codex.binary: unavailable\n");
    assert!(!fixture.home.join("peer-pid").exists());
    assert!(!fixture.directory.path().join("credential").exists());
    drop(fixture.owner());
}

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_invalid_search_rejects_before_trace_home_or_connection() {
    let fixture = fixture::embedded_voice::EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let path = fixture.root().join("bridge.toml");
    let absent = fixture.root().join("absent-codex-home");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\n[codex]\n", "\n[codex]\nweb_search='invalid-private-input'\n")
        .replace(
            &fixture.root().join("codex-home").display().to_string(),
            &absent.display().to_string(),
        );
    std::fs::write(path, text).unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    process.collect(2).await;
    assert_eq!(
        process.stderr().await,
        "echo-bridge: codex.web_search: invalid type or value\n"
    );
    assert!(process.lines.next_line().await.unwrap().is_none());
    assert!(!absent.exists());
    assert!(!fixture.root().join("trace").exists());
    fixture.assert_released();
    voice_entry::assert_no_dial(&fixture.satellite).await;
}

#[cfg(not(feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge and local Python"]
async fn codex_embed_disabled_rejects_voice_and_status_before_runtime() {
    let fixture = Fixture::new("chatgpt");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    voice_entry::configure(&fixture, listener.local_addr().unwrap().port());
    let path = fixture.directory.path().join("bridge.toml");
    let absent = fixture.directory.path().join("absent-codex-home");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\n[codex]\n", "\n[codex]\nlaunch = 'embedded'\n")
        .replace(&fixture.home.display().to_string(), &absent.display().to_string());
    std::fs::write(path, text).unwrap();
    for args in [
        &["--config", "bridge.toml", "--trace", "trace"][..],
        &["status", "--config", "bridge.toml"][..],
    ] {
        fixture
            .invoke(
                args,
                2,
                "",
                "echo-bridge: codex.launch: embedded requires the codex-embed feature\n",
            )
            .await;
    }
    assert!(!absent.exists());
    assert!(!fixture.home.join("launches").exists());
    assert!(!fixture.directory.path().join("trace").exists());
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
}
