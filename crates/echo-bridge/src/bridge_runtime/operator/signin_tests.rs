//! T3: real operator/screen/supervisor with a controlled in-process account generation.
use super::*;
use crate::bridge_operator::parse;
use serde_json::json;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
// Observation ceiling; no product timeout changes.
const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);

#[path = "codex_fixture.rs"]
mod fixture;
use fixture::{Completion, Fixture, Login};

mod bridge_wire_auth {
    use super::*;

    pub fn config(directory: &Path, mode: &str, auth: &str) {
        let template = include_str!("../../../../../examples/bridge.example.toml")
            .replace("echo.example.invalid", "127.0.0.1")
            .replace("0.0.0.0:16900", "127.0.0.1:0") // lint-rules: allow-literal replace inert example listener with loopback
            .replace("credentials/live.json", "credential")
            .replace("mode = \"chatgpt\"", &format!("mode = \"{mode}\""));
        std::fs::write(directory.join("bridge.toml"), format!("{template}\n{auth}")).unwrap();
    }
}

fn prepare(fixture: &Fixture, browser: bool) -> (echo_config::BridgeConfig, OperatorCommand) {
    let mut args = vec![
        "signin".into(),
        "--config".into(),
        fixture.directory.path().join("bridge.toml").display().to_string(),
    ];
    if browser {
        args.push("--browser".into());
    }
    parse(&args).unwrap().unwrap().prepare().unwrap().into_parts()
}

type ScreenObserver = tokio::sync::oneshot::Sender<(
    std::net::SocketAddr,
    tokio::sync::mpsc::Receiver<echo_screen_contract::UiAction>,
)>;

// Hand the bound screen's address and released actions to the test.
fn observer(observe: ScreenObserver) -> Bound {
    Box::new(move |screen: &mut Screen| {
        let address = screen.address().ok_or(Error::Screen)?;
        let _ = observe.send((address, screen.release_observer()?));
        Ok(())
    })
}

fn released(
    fixture: &Fixture,
    actions: &mut tokio::sync::mpsc::Receiver<echo_screen_contract::UiAction>,
    generations: usize,
) {
    fixture.assert_released(generations);
    // All action senders belong to this listener's router and accepted tasks.
    // Their destruction follows the explicit listener drop in screen_listener.
    assert_eq!(
        actions.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
    );
}

async fn screen(address: SocketAddr) -> tokio::io::Lines<BufReader<tokio::net::TcpStream>> {
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket
        .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(socket).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
    lines
}

async fn next_state(lines: &mut tokio::io::Lines<BufReader<tokio::net::TcpStream>>) -> Option<serde_json::Value> {
    while let Some(line) = lines.next_line().await.unwrap() {
        if let Some(data) = line.strip_prefix("data: ") {
            return Some(serde_json::from_str(data).unwrap());
        }
    }
    None
}

#[tokio::test]
async fn codex_operator_matching_completion_handles_both_prompts() {
    Box::pin(exercise_completion(false, Completion::Success)).await;
    Box::pin(exercise_completion(true, Completion::Success)).await;
}

#[tokio::test]
async fn codex_operator_failed_completion_and_disconnect_publish_relink_before_release() {
    Box::pin(exercise_completion(false, Completion::Refused)).await;
    Box::pin(exercise_completion(false, Completion::Disconnected)).await;
}

async fn exercise_completion(browser: bool, outcome: Completion) {
    let fixture = Fixture::new();
    let success = matches!(outcome, Completion::Success);
    let auth = fixture.home.join("auth.json");
    let prior_auth = b"synthetic auth bytes";
    if !success {
        let lease = fixture.owner();
        std::fs::write(&auth, prior_auth).unwrap();
        drop(lease);
    }
    let login = Arc::new(Login {
        browser,
        outcome,
        waiting: tokio::sync::Notify::new(),
        complete: tokio::sync::Notify::new(),
    });
    let prompt = if browser {
        "url: http://127.0.0.1:12345/authorize\n"
    } else {
        "code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n"
    };
    let (observe, observed) = tokio::sync::oneshot::channel();
    let operation = async {
        let mut output = Vec::new();
        let result = execute_with_supervisor(
            prepare(&fixture, browser),
            fixture.owner_with_login(Some(login.clone())),
            &mut output,
            std::future::pending(),
            Some(observer(observe)),
        )
        .await;
        (result, output)
    };
    let monitor = async {
        let (address, actions) = observed.await.unwrap();
        observe_completion(address, &login, prompt, success).await;
        actions
    };
    let ((result, output), mut actions) = tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        Box::pin(async { tokio::join!(operation, monitor) }),
    )
    .await
    .expect("operator sign-in did not settle after the controlled outcome");
    let (expected, suffix) = if success {
        (Ok(()), "signed in\n")
    } else {
        (Err(Error::Authorization), "")
    };
    assert_eq!(result, expected);
    assert_eq!(output, format!("{prompt}{suffix}").as_bytes());
    released(&fixture, &mut actions, 1);
    if success {
        assert!(!auth.exists());
    } else {
        assert!(std::fs::read(auth).unwrap() == prior_auth);
    }
}

async fn observe_completion(address: SocketAddr, login: &Login, prompt: &str, success: bool) {
    // Reaching the wait for the matching outcome proves the foreign completion
    // did not finish sign-in.
    login.waiting.notified().await;
    let mut lines = screen(address).await;
    assert_eq!(
        next_state(&mut lines).await,
        Some(json!({"seq":1,"state":{"state":"ready","message":prompt}}))
    );
    login.complete.notify_one();
    if !success {
        assert_eq!(
            next_state(&mut lines).await,
            Some(json!({"seq":2,"state":{"state":"error","relink":true,
                "message":"Run echo-bridge signin with your config, then restart the bridge."}}))
        );
    }
    assert_eq!(next_state(&mut lines).await, None);
}

#[tokio::test]
async fn codex_operator_cancellation_and_output_failure_await_cleanup() {
    let fixture = Fixture::new();
    let (cancel, cancelled) = tokio::sync::oneshot::channel();
    let (observe, observed) = tokio::sync::oneshot::channel();
    let operation = async {
        let mut output = Vec::new();
        let result = execute_with_supervisor(
            prepare(&fixture, false),
            fixture.owner(),
            &mut output,
            async {
                let _ = cancelled.await;
            },
            Some(observer(observe)),
        )
        .await;
        (result, output)
    };
    let monitor = async {
        let (address, mut actions) = observed.await.unwrap();
        assert_eq!(actions.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty));
        let mut screen = screen(address).await;
        assert_eq!(
            next_state(&mut screen).await,
            Some(
                json!({"seq":1,"state":{"state":"ready","message":"code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n"}})
            )
        );
        assert_eq!(actions.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty));
        cancel.send(()).unwrap();
        (actions, screen)
    };
    let ((result, output), (mut actions, mut screen)) = tokio::join!(operation, monitor);
    assert_eq!(result, Err(Error::Control));
    assert_eq!(output, b"code: TEST-CODE\nurl: http://127.0.0.1:12345/verify\n");
    released(&fixture, &mut actions, 1);
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        while let Some(line) = screen.next_line().await.unwrap() {
            assert!(!line.starts_with("data: "));
        }
    })
    .await
    .unwrap();
    output_failure(&fixture).await;
    assert!(!fixture.home.join("auth.json").exists());
}

async fn output_failure(fixture: &Fixture) {
    let (observe, observed) = tokio::sync::oneshot::channel();
    let operation = async {
        let mut writer = std::io::Cursor::new([0_u8; 0]);
        execute_with_supervisor(
            prepare(fixture, false),
            fixture.owner(),
            &mut writer,
            std::future::pending(),
            Some(observer(observe)),
        )
        .await
    };
    let monitor = async {
        let (_, mut actions) = observed.await.unwrap();
        assert_eq!(actions.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Empty));
        actions
    };
    let (result, mut actions) = tokio::join!(operation, monitor);
    assert_eq!(result, Err(Error::Control));
    released(fixture, &mut actions, 2);
}
