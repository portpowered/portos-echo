//! T3: configured HTTP saves coalesce while actual playback awaits Played.
//! Typed Codex, fake media/device, and loopback application interfaces.
use super::*;
use echo_link::fake::Command;
use settings_editing_cases::seed_settings;
use settings_fixture::{settings_runtime_patch, settings_runtime_url};

#[path = "../../../../../echo-bridge/tests/codex_operator/configured/settings_editing_cases.rs"]
mod settings_editing_cases;

#[path = "../../../../../echo-bridge/tests/codex_operator/configured/settings_fixture.rs"]
mod settings_fixture;

mod account_voice;
mod muse;
mod recovery;

#[tokio::test(start_paused = true)]
async fn t3_voice_overlay_stored_is_ignored_and_no_voice_is_sent() {
    // Owner, 2026-12-04: the call uses the ChatGPT account's voice. A voice
    // saved by an older bridge loads, is dropped, and never reaches Codex.
    let fixture = Fixture::new(Scenario::StoredVoice);
    let mut startup = settings_startup(&fixture, None);
    let raw = "[codex]\nvoice = 'himari'\n[voice]\nsession_listen_enabled = false\n";
    let home = &startup.base.home.as_ref().unwrap().dir;
    std::fs::write(home.join("settings.toml"), raw).unwrap();
    startup.overlay = echo_config::SettingsOverlay::from_toml_str(raw).unwrap();
    startup.config = startup.overlay.apply_to(&startup.base).unwrap();
    let path = fixture.directory.path().join("voice-trace");
    let owner = Configured::from_effective(startup, path.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let observer = Observer::default();
    let closed = Arc::new(AtomicUsize::new(0));
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.launch(owner.execute_with_settings(
        FakeConnector::new(observer.clone()),
        async || Ok(media(&closed)),
        vec![],
        async { stopping.await.unwrap() },
    ));
    let inspect = async {
        let address = screen_address(&path, 0).await;
        let _screen = ready(address).await;
        observer.wake("saved voice fixture", vec![]);
        while !observer.commands().contains(&Command::Stop) {
            assert!(trace(&path).iter().all(|row| row["event"] != "bridge.recovering"));
            tokio::task::yield_now().await;
        }
        observer.finish(Ok(()));
        while trace(&path).iter().all(|row| row["event"] != "bridge.run_completed") {
            tokio::task::yield_now().await;
        }
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert!(!result.unwrap().restart_requested);
    assert_eq!(fixture.peer.parameters("thread/realtime/start").get("voice"), None);
    let rows = trace(&path);
    let starts: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "call.realtime_start_sent")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0]["voice_source"], "account");
    assert_eq!(starts[0].get("voice"), None);
    fixture.released(1);
}

#[tokio::test]
async fn t3_settings_configured_active_saves_wait_for_played_and_coalesce_cleanup() {
    let fixture = Fixture::new(Scenario::Reply);
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let startup = settings_startup(&fixture, Some(spoof.url()));
    let path = fixture.directory.path().join("active-settings-trace");
    let owner = Configured::from_effective(startup, path.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let observer = Observer::default();
    let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let work = fixture.launch(owner.execute_with_settings(
        FakeConnector::new(observer.clone()),
        async || Ok(media(&closed)),
        vec![],
        std::future::pending(),
    ));
    let completion = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::pin!(work);
        tokio::select! {
            _ = &mut work => panic!("generation ended before Played"),
            () = save_during_playback(&observer, &path, &closed) => (),
        }
        observer.finish(Ok(()));
        work.await.unwrap()
    }))
    .await
    .unwrap();
    assert!(completion.restart_requested);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    assert_eq!(observer.commands().last(), Some(&Command::Close));
    assert_coalesced(&path, &mut completion.settings.unwrap());
    fixture.released(1);
    spoof.shutdown().await.unwrap();
}

fn settings_startup(fixture: &Fixture, url: Option<&str>) -> echo_config::EffectiveConfig {
    let mut base = fixture.config(url);
    let home = fixture.directory.path().join("agent-home");
    base.home = Some(echo_config::HomeConfig {
        dir: home.clone(),
        agent_tools: echo_config::AgentTools {
            notes: false,
            prompts: false,
        },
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

async fn save_during_playback(observer: &Observer, path: &Path, closed: &std::sync::atomic::AtomicUsize) {
    let address = screen_address(path, 0).await;
    let _screen = ready(address).await;
    observer.wake("held reply", vec![]);
    while !observer.commands().contains(&Command::Stop) {
        assert!(trace(path).iter().all(|row| row["event"] != "bridge.recovering"));
        tokio::task::yield_now().await;
    }
    for patch in [
        json!({"agent":{"daily_request_cap":"3"}}),
        json!({"voice":{"session_listen_seconds":4}}),
    ] {
        assert_eq!(
            settings_runtime_patch(address, patch).await,
            json!({"version":1,"restart_pending":true})
        );
    }
    pending_snapshot(address).await;
    assert_eq!(closed.load(Ordering::SeqCst), 0);
    assert!(!observer.commands().contains(&Command::Close));
    let rows = trace(path);
    for event in ["settings.restart_prepared", "bridge.run_completed"] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), 0);
    }
}

async fn pending_snapshot(address: SocketAddr) {
    // A completed HTTP snapshot crosses the live host after both commits.
    let snapshot: Value = reqwest::Client::new()
        .get(settings_runtime_url(address, "/settings/v1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], "3");
    assert_eq!(snapshot["settings"]["voice"]["session_listen_seconds"], 4);
    assert_eq!(snapshot["restart_pending"], true);
}

fn assert_coalesced(path: &Path, host: &mut crate::bridge_settings::SettingsHost) {
    use echo_screen_server::{SettingsOperation, SettingsReply};
    let SettingsReply::Snapshot(snapshot) = host.transaction(
        SettingsOperation::Snapshot,
        echo_screen_contract::settings_v1::LinkStatusV1::Unconfigured,
    ) else {
        unreachable!("retained host refused snapshot")
    };
    assert!(snapshot.restart_pending);
    assert_eq!(snapshot.settings.agent.daily_request_cap.as_str(), "3");
    assert_eq!(snapshot.settings.voice.session_listen_seconds, 4);
    let rows = trace(path);
    for event in ["bridge.run_completed", "settings.restart_prepared"] {
        assert_eq!(rows.iter().filter(|row| row["event"] == event).count(), 1);
    }
    let completed = rows
        .iter()
        .position(|row| row["event"] == "bridge.run_completed")
        .unwrap();
    let restarting = rows
        .iter()
        .position(|row| row["event"] == "settings.restart_prepared")
        .unwrap();
    assert!(completed < restarting);
}

#[tokio::test]
async fn t3_settings_configured_saved_prompts_reach_next_call_without_restart() {
    let fixture = Fixture::new(Scenario::Reply);
    let spoof = echo_spoof_mcp::Spoof::start(echo_spoof_mcp::Options::default())
        .await
        .unwrap();
    let mut startup = settings_startup(&fixture, Some(spoof.url()));
    // The run's listen window after the reply is not under test; on this
    // real-time runtime it would hold the run three wall seconds.
    startup.base.voice.session_listen_enabled = false;
    startup.config.voice.session_listen_enabled = false;
    let path = fixture.directory.path().join("prompt-settings-trace");
    let owner = Configured::from_effective(startup, path.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let observer = Observer::default();
    let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.launch(owner.execute_with_settings(
        FakeConnector::new(observer.clone()),
        async || Ok(media(&closed)),
        vec![],
        async { stopping.await.unwrap() },
    ));
    let inspect = async {
        saved_prompt_call(&fixture, &observer, &path).await;
        stop.send(()).unwrap();
    };
    let (result, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, inspect)
    }))
    .await
    .unwrap();
    assert!(!result.unwrap().restart_requested);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    saved_prompt_events(&path);
    assert_eq!(observer.commands().last(), Some(&Command::Close));
    assert_eq!(
        trace(&path)
            .iter()
            .filter(|row| row["event"] == "settings.restart_prepared")
            .count(),
        0
    );
    fixture.released(1);
    spoof.shutdown().await.unwrap();
}

async fn saved_prompt_call(fixture: &Fixture, observer: &Observer, path: &Path) {
    let address = screen_address(path, 0).await;
    let _screen = ready(address).await;
    save_prompts(fixture, address).await;
    observer.wake("saved prompt fixture", vec![]);
    while !observer.commands().contains(&Command::Stop) {
        assert!(trace(path).iter().all(|row| row["event"] != "bridge.recovering"));
        tokio::task::yield_now().await;
    }
    let runner = fixture.peer.parameters("thread/start");
    let voice = fixture.peer.parameters("thread/realtime/start");
    // The saved text and the bridge's own session guidance (after the
    // runner's text, ahead of the voice's), then exactly one call-start
    // snapshot shared by the runner and the voice. The screen is served, so
    // the faces' guidance follows the runner's snapshot and the voice's text.
    let snapshot = |sent: &Value, prefix: String, trailer: String| -> String {
        let sent = sent.as_str().unwrap();
        let suffix = sent.strip_prefix(&prefix).unwrap().strip_suffix(&trailer).unwrap();
        assert!(suffix.starts_with("\n[Call-start context: "));
        assert_eq!(sent.matches("[Call-start context:").count(), 1);
        suffix.to_owned()
    };
    let suffix = snapshot(
        &runner["baseInstructions"],
        format!(
            "saved runner\n\n\n{}\nTo edit a photo you just took, call image_gen with `num_last_images_to_include: 1` and no `referenced_image_paths`, straight after the snapshot; then show the saved image with `screen_render`.",
            echo_config::RUNNER_SESSION_GUIDANCE
        ),
        format!("\n\n{}", echo_config::RUNNER_EMOTION_GUIDANCE),
    );
    let voice = snapshot(
        &voice["prompt"],
        format!(
            "{}\n\nsaved voice\nÃƒÂ¨Ã‚ÂªÃ…Â¾ \n\n\n{}",
            echo_config::LIVE_SESSION_GUIDANCE,
            echo_config::LIVE_EMOTION_GUIDANCE
        ),
        String::new(),
    );
    assert_eq!(voice, suffix);
    observer.finish(Ok(()));
    while trace(path).iter().all(|row| row["event"] != "bridge.run_completed") {
        tokio::task::yield_now().await;
    }
}

async fn save_prompts(fixture: &Fixture, address: SocketAddr) {
    for (kind, text) in [("voice", "saved voice\nÃƒÂ¨Ã‚ÂªÃ…Â¾ \n"), ("runner", "saved runner\n")] {
        let response = reqwest::Client::new()
            .post(settings_runtime_url(address, &format!("/settings/v1/prompts/{kind}")))
            .json(&json!({"version":1,"text":text}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"version":1,"restart_pending":false})
        );
        assert_eq!(
            std::fs::read_to_string(fixture.directory.path().join(format!("agent-home/prompts/{kind}.md"))).unwrap(),
            text
        );
    }
}

fn saved_prompt_events(path: &Path) {
    let rows = trace(path);
    let saved: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "prompt.saved")
        .map(|row| row["prompt"].as_str().unwrap())
        .collect();
    assert_eq!(saved, ["voice", "runner"]);
    assert_eq!(
        rows.iter()
            .filter(|row| row["event"] == "settings.reexec_attempt")
            .count(),
        0
    );
}
