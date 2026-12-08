//! T3: paired relink and the independent account read after successful sign-in.
use super::super::test_observers::{Screen, screen_address, screen_state, screen_stream};
use super::startup_transport::{CODE, VERIFY};
use super::*;
use std::time::UNIX_EPOCH;

const EPOCH: u64 = 1_800_000_000;

#[tokio::test(start_paused = true)]
async fn t3_bridge_screen_signin_success_without_account_keeps_health_latched() {
    check_signin(false).await;
}

#[tokio::test(start_paused = true)]
async fn t3_bridge_screen_signin_plays_after_the_account_is_admitted() {
    check_signin(true).await;
}

async fn check_signin(admit: bool) {
    let _clock = Clock::hold();
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path().join("codex-home");
    let fixture = Fixture {
        trace: directory.path().join("trace"),
        observer: Observer::default(),
        backend: Backend::new(Reply::SignInWithoutAccount),
    };
    let owner = Configured::from_effective(
        startup(directory.path(), &home),
        fixture.trace.clone(),
        ([127, 0, 0, 1], 0).into(),
    )
    .unwrap();
    let (stop, stopping) = oneshot::channel();
    let run = owner.execute_with_settings(
        FakeConnector::new(fixture.observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!("signed-out voice never wakes") },
        vec![],
        async { stopping.await.unwrap() },
    );
    let anchor = Some((UNIX_EPOCH + Duration::from_secs(EPOCH), tokio::time::Instant::now()));
    let work = fixture.backend.scope(crate::bridge_time::SIM_TIME.scope(anchor, run));
    let inspect = async {
        observe_recheck(&fixture, admit).await;
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(async { tokio::join!(work, inspect) }).await;
    if admit {
        assert!(result.is_ok());
        assert_eq!(count(&fixture.rows(), "connect.chime_played"), 1);
        assert_eq!(count(&fixture.rows(), "auth.signin_completed"), 1);
    } else {
        assert!(matches!(result, Err(Error::Authorization)));
        assert_failed_check(&fixture, home);
    }
    assert_eq!(fixture.backend.started.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.backend.joined.load(Ordering::SeqCst), 3);
}

fn assert_failed_check(fixture: &Fixture, home: PathBuf) {
    assert_eq!(fixture.observer.commands(), []);
    let mut owner = SupervisorConfig::new(home);
    owner.home_mode = HomeMode::Chatgpt;
    let lease = LocalHome::reserve(&owner).unwrap();
    assert!(!lease.path().join("auth.json").exists());
    let rows = fixture.rows();
    assert_eq!(count(&rows, "bridge.ready"), 0);
    // Boot supervision's receipt: once per signed-out wait, after the relink it explains.
    let position = |event: &str| rows.iter().position(|row| row["event"] == event).unwrap();
    assert!(count(&rows, "bridge.awaiting_signin") >= 1);
    assert!(position("auth.relink_required") < position("bridge.awaiting_signin"));
    let completed: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "auth.signin_completed")
        .collect();
    assert_eq!(count(&rows, "connect.chime_played"), 0);
    let skipped: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "connect.chime_skipped")
        .collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["reason"], "admission_failed");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0]["reason"], Value::Null);
    let trace = std::fs::read_to_string(&fixture.trace).unwrap();
    assert!(!trace.contains(CODE));
    assert!(!trace.contains(VERIFY));
    assert_presentation_released(&rows);
}

fn startup(root: &Path, home: &Path) -> echo_config::EffectiveConfig {
    let mut config = config(root, home);
    let dir = root.join("agent-home");
    std::fs::create_dir(&dir).unwrap();
    config.home = Some(echo_config::HomeConfig {
        dir,
        agent_tools: echo_config::AgentTools::default(),
    });
    echo_config::EffectiveConfig {
        base: config.clone(),
        config,
        overlay: echo_config::SettingsOverlay::default(),
        warning: None,
        deprecations: Vec::new(),
    }
}

async fn observe_recheck(fixture: &Fixture, admit: bool) {
    let mut screen = start_signin(fixture).await;
    if admit {
        *fixture.backend.reply.lock().unwrap() = Reply::Chatgpt;
    }
    fixture.backend.complete_login.notify_one();
    if admit {
        acknowledge_fanfare(fixture).await;
        return;
    }
    expect_relink(&mut screen, "ChatGPT still needs sign-in. Sign in to try again.").await;
    assert_eq!(fixture.health().await["relink_required"], true);
}

async fn start_signin(fixture: &Fixture) -> Screen {
    let address = screen_address(&fixture.trace, 0).await;
    let mut screen = screen_stream(address).await;
    expect_relink(&mut screen, "Sign in to ChatGPT.").await;
    let mut url = reqwest::Url::parse("http://127.0.0.1/actions?token=synthetic-screen-pair").unwrap();
    url.set_port(Some(address.port())).unwrap();
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(url)
        .json(&json!({"action":"relink"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    expect_signin(&mut screen).await;
    assert_eq!(fixture.backend.login_requests.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.health().await["relink_required"], true);
    screen
}

async fn acknowledge_fanfare(fixture: &Fixture) {
    fixture.ready().await;
    for frame in 1..=94 {
        expect_command(fixture, |commands| {
            commands.iter().filter(|c| matches!(c, Command::Frame(_))).count() >= frame
        })
        .await;
        tokio::time::advance(Duration::from_millis(20)).await;
    }
    tokio::time::advance(Duration::from_millis(200)).await;
    expect_command(fixture, |commands| {
        commands.iter().any(|c| matches!(c, Command::Cut(_)))
    })
    .await;
    fixture.observer.finish(Ok(()));
    fixture.until("connect.chime_played", 1).await;
}

async fn expect_command(fixture: &Fixture, exists: impl Fn(&[Command]) -> bool) {
    for _ in 0..1000 {
        if exists(&fixture.observer.commands()) {
            return;
        }
        tokio::task::yield_now().await;
    }
    let rows: Vec<_> = fixture
        .rows()
        .into_iter()
        .map(|r| (r["event"].clone(), r["reason"].clone()))
        .collect();
    let frames = fixture
        .observer
        .commands()
        .iter()
        .filter(|c| matches!(c, Command::Frame(_)))
        .count();
    unreachable!("missing speaker command after {frames} frames: {rows:?}");
}

async fn expect_signin(screen: &mut Screen) {
    let mut state = loop {
        let state = screen_state(screen).await;
        if state["state"] == "open_ai_signin" {
            break state;
        }
    };
    let attempt = state["attempt_id"]
        .as_str()
        .unwrap()
        .strip_prefix("attempt-1-")
        .unwrap();
    assert_eq!(attempt.len(), 16);
    assert!(attempt.bytes().all(|byte| byte.is_ascii_hexdigit()));
    state["attempt_id"] = json!("attempt-1");
    assert_eq!(
        state,
        json!({"state":"open_ai_signin","attempt_id":"attempt-1","user_code":CODE,
        "verification_uri":VERIFY,"expires_at_unix":EPOCH + 300,"muted":false})
    );
}

async fn expect_relink(screen: &mut Screen, message: &str) {
    let expected = json!({"state":"open_ai_relink","message":message,"starting":false,"muted":false});
    while screen_state(screen).await != expected {}
}
