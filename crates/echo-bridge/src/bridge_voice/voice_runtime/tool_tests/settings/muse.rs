//! T3: real Settings dispatch and typed Codex catalog: unpair withdraws Muse from the next generation.
use super::*;
use crate::{bridge_muse::PAIRING, bridge_settings::SettingsHost, bridge_voice::RuntimeCompletion};
use echo_config::{EffectiveConfig, MuseConfig};
use echo_svc_muse::{fake::FakeMuse, import_pairing};

#[tokio::test]
async fn t3_settings_muse_unpair_withdraws_the_next_catalog() {
    let fixture = Fixture::new(Scenario::MuseReplacement);
    let fake = FakeMuse::start().await.unwrap();
    let mut startup = settings_startup(&fixture, None);
    let muse = configure(&fixture, &fake, &mut startup);
    let trace = fixture.directory.path().join("runtime-muse");
    let mut runtime = Configured::from_effective(startup, trace.clone(), ([127, 0, 0, 1], 0).into())
        .unwrap()
        .with_launch(crate::bridge_voice::fixture_launch());
    let first = catalog_turn(&fixture, &trace, &mut runtime, None, true).await;
    assert!(!first.restart_requested);
    assert!(!muse.state_dir.join(PAIRING).exists());
    let second = catalog_turn(&fixture, &trace, &mut runtime, first.settings, false).await;
    assert!(!second.restart_requested);
    let states: Vec<_> = super::trace(&trace)
        .into_iter()
        .filter(|row| row["event"] == "muse.link")
        .map(|row| row["state"].clone())
        .collect();
    assert!(states.contains(&json!("pairingremoved")), "{states:?}");
    assert_eq!(states.last(), Some(&json!("stopped")));
    writeln!(
        std::io::stdout().lock(),
        "Muse catalog: ask_muse before=1 after_unpair=0; pairing removed; link states={states:?}"
    )
    .unwrap();
}

fn configure(fixture: &Fixture, fake: &FakeMuse, startup: &mut EffectiveConfig) -> MuseConfig {
    let root = fixture.directory.path();
    let muse = MuseConfig {
        state_dir: root.join("muse"),
        ca_file: Some(root.join("muse-roots.pem")),
    };
    std::fs::create_dir(&muse.state_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&muse.state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    import_pairing(&muse.state_dir.join(PAIRING), &fake.upstream_pairing()).unwrap();
    std::fs::write(root.join("muse-roots.pem"), fake.roots_pem()).unwrap();
    startup.base.muse = Some(muse.clone());
    startup.config = startup.overlay.apply_to(&startup.base).unwrap();
    muse
}

async fn catalog_turn(
    fixture: &Fixture,
    path: &Path,
    runtime: &mut Configured,
    retained: Option<Box<SettingsHost>>,
    before_clear: bool,
) -> RuntimeCompletion {
    fixture.peer.requests.lock().unwrap().clear();
    let observer = Observer::default();
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let work = fixture.launch(runtime.execute_generation(
        FakeConnector::new(observer.clone()),
        async || Ok(media(&Arc::default())),
        vec![],
        async {
            // Dropping the sender is not a shutdown.
            if stopping.await.is_err() {
                std::future::pending::<()>().await;
            }
        },
        retained,
    ));
    let journey = async {
        let address = screen_address(path, usize::from(!before_clear)).await;
        let _screen = settings_ready(address).await;
        observer.wake("catalog fixture", vec![]);
        while !observer.commands().contains(&Command::Stop) {
            tokio::task::yield_now().await;
        }
        let thread = fixture.peer.parameters("thread/start");
        let tools = thread["dynamicTools"].as_array().unwrap();
        assert_eq!(
            tools.iter().filter(|tool| tool["name"] == "ask_muse").count(),
            usize::from(before_clear)
        );
        if before_clear {
            clear(address).await;
        }
        observer.finish(Ok(()));
        stop.send(()).unwrap();
    };
    let (completion, ()) = Box::pin(tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        tokio::join!(work, journey)
    }))
    .await
    .unwrap();
    fixture.released(if before_clear { 1 } else { 2 });
    completion.unwrap()
}

async fn settings_ready(address: SocketAddr) -> Screen {
    let mut screen = super::super::super::test_observers::screen_stream(address).await;
    while screen_state(&mut screen).await["message"] != "Echo Live ready" {}
    screen
}

async fn clear(address: SocketAddr) {
    let url = settings_runtime_url(address, "/settings/v2");
    let client = reqwest::Client::new();
    let receipt = client
        .patch(url.clone())
        .json(&json!({"version":2,"settings":{"muse":{"clear":true}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), reqwest::StatusCode::OK);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"version":2,"restart_pending":false})
    );
    let response = client.get(url).query(&[("include_muse", true)]).send().await.unwrap();
    let snapshot: Value = response.json().await.unwrap();
    assert_eq!(snapshot["muse"], json!({"configured":false,"reachability":"unchecked"}));
}
