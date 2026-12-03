//! T3: delivered CLI, controlled stdio account process and paired loopback screen.
use super::*;
mod configured;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[path = "fixture/embedded_signin.rs"]
mod embedded_signin;
mod fixture;
mod host;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[path = "voice_entry/idle_probe.rs"]
mod idle_probe;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
mod settings_link;
mod voice_entry;
#[cfg(all(target_os = "linux", feature = "codex-embed"))]
use fixture::signin_screen;
use fixture::{Fixture, screen_address};
use std::net::SocketAddr;

#[cfg(not(feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_import_and_kill_work_without_claiming_the_codex_home() {
    use echo_codex::codex_supervisor::HomeMode;
    let fixture = fixture::embedded_voice::EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let owner = fixture.lease(HomeMode::Chatgpt).unwrap();
    let source = fixture.root().join("source");
    std::fs::write(&source, "synthetic source bytes").unwrap();
    fixture
        .invoke(
            &["import-codex", "--config", "bridge.toml", "--path", "source"],
            2,
            "",
            "echo-bridge: use signin with the configured Codex home\n",
        )
        .await;
    assert_eq!(std::fs::read(&source).unwrap(), b"synthetic source bytes");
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
    assert!(!fixture.root().join("credential").exists());
    assert_eq!(fixture.refreshes(), 0);
    fixture.assert_released();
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

#[cfg(all(target_os = "linux", feature = "codex-embed"))]
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_status_requires_home_and_works_with_an_empty_binary_cache() {
    let fixture = fixture::embedded_voice::EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let path = fixture.root().join("bridge.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let (without_codex, _) = text.split_once("\n[codex]\n").unwrap();
    std::fs::write(&path, without_codex).unwrap();
    let status = ["status", "--config", "bridge.toml"];
    fixture
        .invoke(&status, 2, "", "echo-bridge: codex.home: required for Codex runtime\n")
        .await;
    std::fs::write(&path, &text).unwrap();
    let mut command = fixture.operator_command(&status);
    command
        .env("ECHO_CODEX_CACHE_DIR", fixture.root().join("empty-cache"))
        .env("ECHO_CODEX_OFFLINE", "1");
    assert_cli(&mut command, 0, "mode: chatgpt\naccount: ****\nexpires: n/a\n", "").await;
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(!fixture.root().join("empty-cache").exists());
    assert!(!fixture.root().join("credential").exists());
    assert_eq!(fixture.refreshes(), 0);
    fixture.assert_released();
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
