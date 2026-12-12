//! T3: typed account admission, loopback presentation, and a controlled device.
use super::super::test_observers::{screen_address, screen_state, screen_stream, trace};
use super::*;
use crate::bridge_voice::{HostOptions, with_device};
use echo_config::{CodexConfig, LiveMode};
use echo_link::LinkConnector;
use tokio::{io::AsyncReadExt, time::Instant};

mod kill;

const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(30);

struct DeviceFixture {
    directory: tempfile::TempDir,
    owner: SupervisorConfig,
    backend: Arc<Backend>,
}

impl DeviceFixture {
    fn new(reply: Reply) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let mut owner = SupervisorConfig::new(directory.path().join("codex-home"));
        owner.home_mode = HomeMode::Chatgpt;
        Self {
            directory,
            owner,
            backend: Backend::new(reply),
        }
    }

    fn config(&self) -> BridgeConfig {
        super::config(self.directory.path(), &self.owner.codex_home)
    }

    fn assert_owned(&self) {
        assert!(matches!(
            LocalHome::reserve(&self.owner),
            Err(echo_codex::codex_supervisor::ProcessError::PrivateHome)
        ));
    }

    fn released(&self, generations: usize) {
        assert_eq!(self.backend.started.load(Ordering::SeqCst), generations);
        assert_eq!(self.backend.joined.load(Ordering::SeqCst), generations);
        if generations != 0 {
            drop(LocalHome::reserve(&self.owner).unwrap());
        }
    }
}

fn presentation_owned(rows: &[Value]) {
    assert!(
        rows.iter()
            .all(|row| row["event"] != "health.released" && row["event"] != "screen.released")
    );
}

fn runtime_options<'a>(
    config: &'a CodexConfig,
    screen: Option<&'a echo_config::ScreenConfig>,
    trace: &'a Path,
) -> crate::bridge_voice::RuntimeOptions<'a> {
    use crate::{bridge_codex, bridge_voice};
    bridge_voice::RuntimeOptions {
        runner_skills: None,
        host: options(config),
        voice: bridge_voice::ServeOptions {
            kill_path: None,
            call: bridge_codex::Options {
                instructions: "synthetic fixture",
                prompt: "synthetic fixture",
                model: None,
                effort: None,
                speed: echo_config::DelegateSpeed::Standard,
                time_zone: None,
                wake_time: crate::bridge_time::now,
                web_search: echo_config::WebSearch::default(),
                exec_cwd: None,
                connections: None,
            },
            tools: vec![],
            session: bridge_voice::SessionOptions {
                listen_timeout: None,
                session_max: std::time::Duration::from_secs(600),
                idle: std::time::Duration::from_secs(1),
                response_timeout: OBSERVATION_TIMEOUT,
                played_timeout: OBSERVATION_TIMEOUT,
                standalone_world: crate::bridge_world::Controller::for_voice_fixture,
                reply_lead_ms: 200,
                muted: false,
            },
            connect_timeout: OBSERVATION_TIMEOUT,
        },
        screen,
        settings_warning: None,
        health: ([127, 0, 0, 1], 0).into(),
        trace,
        delegation: None,
        utc_day: std::sync::Arc::new(|| 10),
        mcp_epoch: None,
    }
}

#[tokio::test]
async fn t3_voice_runtime_prewake_ready_and_cancel_joins_before_presentation_closes() {
    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let config = fixture.config();
    let observer = Observer::default();
    let path = fixture.directory.path().join("runtime-trace");
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.backend.scope(crate::bridge_voice::execute(
        runtime_options(&config.codex, Some(&config.screen), &path),
        Connector {
            fixture: &fixture,
            observer: observer.clone(),
            fail: false,
        },
        async || -> Result<echo_media::Peer, Error> { unreachable!("no wake admits no peer") },
        async {
            stopping.await.unwrap();
        },
    ));
    let inspect = async {
        let address = screen_address(&path, 0).await;
        let mut screen = screen_stream(address).await;
        loop {
            let state = screen_state(&mut screen).await;
            assert_eq!(state["state"], "ready");
            if state["message"] == "Echo Live ready" {
                break;
            }
        }
        assert_eq!(
            observer.commands(),
            [Command::Connect, Command::Capture, Command::Probe]
        );
        presentation_owned(&trace(&path));
        let stalled = stalled_screen_body(address).await;
        stop.send(()).unwrap();
        screen_eof(stalled).await;
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(
        observer.commands(),
        [Command::Connect, Command::Capture, Command::Probe, Command::Close]
    );
    fixture.released(1);
    assert_presentation_released(&trace(&path));
    assert_eq!(
        trace(&path).iter().filter(|row| row["event"] == "bridge.ready").count(),
        1
    );
    assert_eq!(
        trace(&path).iter().filter(|row| row["event"] == "run.started").count(),
        0
    );
}

async fn stalled_screen_body(address: std::net::SocketAddr) -> BufReader<tokio::net::TcpStream> {
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(b"POST /actions?token=synthetic-screen-pair HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n").await.unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(line, "HTTP/1.1 100 Continue\r\n");
    line.clear();
    reader.read_line(&mut line).await.unwrap();
    assert_eq!(line, "\r\n");
    reader
}

async fn screen_eof(mut stream: BufReader<tokio::net::TcpStream>) {
    let mut tail = Vec::new();
    stream.read_to_end(&mut tail).await.unwrap();
    assert_eq!(tail, [] as [u8; 0]);
}

#[tokio::test]
async fn t3_voice_runtime_relink_stays_visible_without_device_or_lease_until_stop() {
    let fixture = DeviceFixture::new(Reply::Rejected("invalid_token"));
    let config = fixture.config();
    let observer = Observer::default();
    let path = fixture.directory.path().join("runtime-trace");
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.backend.scope(crate::bridge_voice::execute(
        runtime_options(&config.codex, Some(&config.screen), &path),
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!() },
        async {
            stopping.await.unwrap();
        },
    ));
    let inspect = async {
        let address = screen_address(&path, 0).await;
        let mut screen = screen_stream(address).await;
        loop {
            let state = screen_state(&mut screen).await;
            if state["relink"] == true {
                assert_eq!(state["state"], "error");
                assert_eq!(
                    state["message"],
                    "Run echo-bridge signin with your config, then restart the bridge."
                );
                break;
            }
        }
        fixture.released(1);
        assert_eq!(observer.commands(), []);
        presentation_owned(&trace(&path));
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert_eq!(result, Err(Error::Authorization));
    assert_presentation_released(&trace(&path));
    let rows = trace(&path);
    assert_eq!(
        rows.iter().filter(|row| row["event"] == "auth.relink_required").count(),
        1
    );
    assert_eq!(rows.iter().filter(|row| row["event"] == "bridge.ready").count(), 0);
    assert!(
        !std::fs::read_to_string(path)
            .unwrap()
            .contains("synthetic private error")
    );
}

#[tokio::test]
async fn t3_voice_runtime_missing_home_has_zero_generation_device_and_call_effects() {
    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let mut config = fixture.config().codex;
    config.home = None;
    let observer = Observer::default();
    let path = fixture.directory.path().join("runtime-trace");
    let result = Box::pin(fixture.backend.scope(crate::bridge_voice::execute(
        runtime_options(&config, None, &path),
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!() },
        std::future::pending(),
    )))
    .await;
    assert_eq!(result, Err(Error::CodexHomeRequired));
    assert_eq!(observer.commands(), []);
    assert!(!fixture.owner.codex_home.exists());
    fixture.released(0);
    assert_eq!(
        trace(&path).iter().filter(|row| row["event"] == "bridge.ready").count(),
        0
    );
    let rows = trace(&path);
    let health: Vec<_> = rows.iter().filter(|row| row["event"] == "health.released").collect();
    assert_eq!(health.len(), 1);
    assert_eq!(health[0]["provider_auth_mode"], "chatgpt");
    assert!(health[0]["elapsed_ms"].is_u64());
    assert_eq!(health[0].as_object().unwrap().len(), 3);
    assert_eq!(count(&rows, "screen.released"), 0);
}

fn options(config: &CodexConfig) -> HostOptions<'_> {
    HostOptions {
        credential_source: None,
        routes: None,
        config,
        mode: LiveMode::Chatgpt,
        api_key: None,
        deadline: Instant::now() + OBSERVATION_TIMEOUT,
        launch: Some(crate::bridge_voice::fixture_launch()),
    }
}

struct Connector<'a> {
    fixture: &'a DeviceFixture,
    observer: Observer,
    fail: bool,
}

impl LinkConnector for Connector<'_> {
    type Link = echo_link::fake::FakeLink;

    async fn connect(&self) -> Result<Self::Link, echo_link::Error> {
        self.fixture.assert_owned();
        if self.fail {
            return Err(echo_link::Error::Transport);
        }
        FakeConnector::new(self.observer.clone()).connect().await
    }
}

#[tokio::test]
async fn t3_codex_device_auth_precedes_connect_and_failure_always_closes_device_and_generation() {
    for fail_session in [false, true] {
        let fixture = DeviceFixture::new(Reply::Chatgpt);
        let config = fixture.config().codex;
        let observer = Observer::default();
        let result = fixture
            .backend
            .scope(with_device(
                options(&config),
                Connector {
                    fixture: &fixture,
                    observer: observer.clone(),
                    fail: false,
                },
                std::future::pending(),
                async |io, _, stopping| {
                    assert!(!*stopping.borrow());
                    assert_eq!(
                        observer.commands(),
                        [Command::Connect, Command::Capture, Command::Probe]
                    );
                    let id = io
                        .begin_request("account/read", &json!({"refreshToken": false}))
                        .unwrap();
                    assert_eq!(io.wait_reply(&id).await.unwrap()["account"]["type"], "chatgpt");
                    if fail_session { Err(Error::Audio) } else { Ok(42) }
                },
            ))
            .await;
        assert_eq!(result, if fail_session { Err(Error::Audio) } else { Ok(42) });
        assert_eq!(
            observer.commands(),
            [Command::Connect, Command::Capture, Command::Probe, Command::Close]
        );
        fixture.released(1);
    }
}

#[tokio::test]
async fn t3_codex_device_cancellation_keeps_io_and_lease_until_callback_cleanup_then_closes() {
    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let config = fixture.config().codex;
    let observer = Observer::default();
    let (entered, admission) = tokio::sync::oneshot::channel();
    let result = fixture
        .backend
        .scope(with_device(
            options(&config),
            FakeConnector::new(observer.clone()),
            async {
                admission.await.unwrap();
            },
            async |io, _, mut stopping| -> Result<(), Error> {
                entered.send(()).unwrap();
                while !*stopping.borrow_and_update() {
                    stopping.changed().await.unwrap();
                }
                // Graceful session cleanup can still use the sole IO borrower.
                let id = io
                    .begin_request("account/read", &json!({"refreshToken": false}))
                    .unwrap();
                assert_eq!(io.wait_reply(&id).await.unwrap()["account"]["type"], "chatgpt");
                assert!(!observer.commands().contains(&Command::Close));
                fixture.assert_owned();
                Err(Error::Control)
            },
        ))
        .await;
    assert_eq!(result, Err(Error::Control));
    assert_eq!(
        observer.commands(),
        [Command::Connect, Command::Capture, Command::Probe, Command::Close]
    );
    fixture.released(1);
}

#[tokio::test]
async fn t3_codex_device_rejected_account_or_missing_home_never_dials() {
    for (reply, has_home) in [
        (Reply::SignedOut, true),
        (Reply::Rejected("invalid_token"), true),
        (Reply::Chatgpt, false),
    ] {
        let fixture = DeviceFixture::new(reply);
        let mut config = fixture.config().codex;
        if !has_home {
            config.home = None;
        }
        let observer = Observer::default();
        let result = fixture
            .backend
            .scope(with_device(
                options(&config),
                FakeConnector::new(observer.clone()),
                std::future::pending(),
                async |_, _, _| -> Result<(), Error> { unreachable!() },
            ))
            .await;
        assert_eq!(
            result,
            Err(if has_home {
                Error::Authorization
            } else {
                Error::CodexHomeRequired
            })
        );
        assert_eq!(observer.commands(), []);
        assert_eq!(fixture.owner.codex_home.exists(), has_home);
        fixture.released(usize::from(has_home));
    }
}

#[tokio::test]
async fn t3_codex_device_connect_failure_joins_and_precancelled_start_has_zero_effects() {
    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let config = fixture.config().codex;
    let observer = Observer::default();
    let result = fixture
        .backend
        .scope(with_device(
            options(&config),
            Connector {
                fixture: &fixture,
                observer: observer.clone(),
                fail: true,
            },
            std::future::pending(),
            async |_, _, _| -> Result<(), Error> { unreachable!() },
        ))
        .await;
    assert_eq!(result, Err(Error::Wyoming));
    assert_eq!(observer.commands(), []);
    fixture.released(1);
    let result = fixture
        .backend
        .scope(with_device(
            options(&config),
            FakeConnector::new(observer.clone()),
            async {},
            async |_, _, _| -> Result<(), Error> { unreachable!() },
        ))
        .await;
    assert_eq!(result, Err(Error::Control));
    assert_eq!(observer.commands(), []);
    fixture.released(1);
}

#[tokio::test(start_paused = true)]
async fn t3_codex_host_missing_home_and_precancelled_admission_have_no_generation() {
    use crate::bridge_codex::with_host;

    let fixture = DeviceFixture::new(Reply::Chatgpt);
    let config = fixture.config().codex;
    for cancelled in [false, true] {
        let mut settings = config.clone();
        if !cancelled {
            settings.home = None;
        }
        let result = fixture
            .backend
            .scope(with_host(
                &settings,
                LiveMode::Chatgpt,
                None,
                Instant::now() + OBSERVATION_TIMEOUT,
                async {
                    if !cancelled {
                        std::future::pending::<()>().await;
                    }
                },
                async |_| -> Result<(), Error> { unreachable!("no account admission") },
            ))
            .await;
        assert_eq!(
            result,
            Err(if cancelled {
                Error::Control
            } else {
                Error::CodexHomeRequired
            })
        );
        assert!(!fixture.owner.codex_home.exists());
    }
    fixture.released(0);
}
