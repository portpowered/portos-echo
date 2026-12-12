//! T3: failed replacement retains the effective configuration and the pending settings.
use super::*;
use crate::{bridge_settings::SettingsHost, bridge_voice::RuntimeCompletion};
use settings_editing_cases::settings_runtime_requests;

#[tokio::test]
async fn t3_settings_configured_recovery_keeps_pending_edits_and_old_active_config() {
    let fixture = Fixture::new(Scenario::Idle);
    let startup = settings_startup(&fixture, None);
    let home = startup.config.home.as_ref().unwrap().dir.clone();
    let path = fixture.directory.path().join("runtime-trace");
    let mut configured = Configured::from_effective(startup, path.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let first = generation(&fixture, &path, &mut configured, None).await;
    assert!(first.restart_requested);
    let mut host = first.settings.unwrap();
    configured.replacement_failed(&mut host).unwrap();
    // Recovery must not reopen any of these as a new startup configuration.
    std::fs::write(fixture.directory.path().join("bridge.toml"), "invalid").unwrap();
    std::fs::write(home.join("settings.toml"), "invalid").unwrap();
    std::fs::write(home.join("prompts/voice.md"), " \n").unwrap();
    let second = generation(&fixture, &path, &mut configured, Some(host)).await;
    assert!(!second.restart_requested);
    let mut host = second.settings.unwrap();
    retained_settings(&mut host);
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
    retained: Option<Box<SettingsHost>>,
) -> RuntimeCompletion {
    let recovering = retained.is_some();
    let observer = Observer::default();
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.launch(configured.execute_generation(
        FakeConnector::new(observer.clone()),
        async || -> Result<echo_media::Peer, Error> { unreachable!("idle creates no peer") },
        vec![],
        async { stopping.await.unwrap() },
        retained,
    ));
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
    fixture.released(usize::from(recovering) + 1);
    result.unwrap()
}

async fn inspect(fixture: &Fixture, path: &Path, recovering: bool, stop: tokio::sync::oneshot::Sender<()>) {
    let address = screen_address(path, usize::from(recovering)).await;
    let mut stream = super::super::super::test_observers::screen_stream(address).await;
    let expected = if recovering {
        json!({"state":"error","relink":false,"message":"Could not restart bridge; saved settings remain pending"})
    } else {
        json!({"state":"ready","message":"Echo Live ready"})
    };
    while screen_state(&mut stream).await != expected {}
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
            screen_state(&mut stream).await,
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

fn retained_settings(host: &mut SettingsHost) {
    use echo_screen_contract::settings_v1::LinkStatusV1;
    use echo_screen_server::{SettingsOperation, SettingsReply};
    let SettingsReply::Snapshot(snapshot) = host.transaction(SettingsOperation::Snapshot, LinkStatusV1::Unconfigured)
    else {
        unreachable!("retained host refused snapshot")
    };
    assert!(snapshot.restart_pending);
    assert_eq!(snapshot.settings.agent.daily_request_cap.as_str(), "3");
    assert_eq!(snapshot.prompts.voice, "saved voice\n");
    assert_eq!(snapshot.prompts.runner, "admitted runner");
}
