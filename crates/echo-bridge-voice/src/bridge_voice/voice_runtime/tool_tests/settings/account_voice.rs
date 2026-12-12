//! T3: the `ChatGPT` account's voice through real Settings HTTP and a fake app
//! server. Owner, 2026-12-04: boot and a stored `codex.voice` never write the
//! account voice; one explicit Settings pick writes it exactly once. Boot
//! removes the stored `codex.voice` from settings.toml.
use super::*;

const READ: &str = "account/voiceSettings/read";
const WRITE: &str = "account/voiceSettings/write";

#[tokio::test]
async fn t3_account_voice_is_written_only_by_an_explicit_settings_pick() {
    let fixture = Fixture::new(Scenario::StoredVoice);
    let mut startup = settings_startup(&fixture, None);
    let raw = "[codex]\nvoice = 'himari'\n[voice]\nsession_listen_enabled = false\n";
    let home = startup.base.home.as_ref().unwrap().dir.clone();
    std::fs::write(home.join("settings.toml"), raw).unwrap();
    startup.overlay = echo_config::SettingsOverlay::from_toml_str(raw).unwrap();
    startup.config = startup.overlay.apply_to(&startup.base).unwrap();
    let path = fixture.directory.path().join("account-voice-trace");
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
        // Boot, the stored voice and the ready screen never write the voice.
        assert_eq!(voice_requests(&fixture)[1], 0);
        pick(address, &fixture).await;
        observer.wake("account voice fixture", vec![]);
        while !observer.commands().contains(&Command::Stop) {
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
    assert_eq!(voice_requests(&fixture), [1, 1]);
    // Boot removed the stored voice once, kept the rest and traced no value.
    let settings = std::fs::read_to_string(home.join("settings.toml")).unwrap();
    let table = |text: &str| text.parse::<toml::Table>().unwrap();
    assert_eq!(
        table(&settings),
        table(
            "[voice]
session_listen_enabled = false
"
        )
    );
    assert_eq!(fixture.peer.parameters(WRITE), json!({"voice":"maple"}));
    // The call itself still sends no voice: the account's voice applies.
    assert_eq!(fixture.peer.parameters("thread/realtime/start").get("voice"), None);
    let event = |name: &str| events(&path, name);
    assert_eq!(event("voice_settings.read"), [json!({"outcome":"ok","listed":2})]);
    assert_eq!(event("voice_settings.write"), [json!({"outcome":"ok","voice":"maple"})]);
    assert_eq!(event("settings.voice_removed"), [json!({})]);
    assert_eq!(event("call.realtime_start_sent")[0]["voice_source"], "account");
    fixture.released(1);
}

/// Read the account's voices, pick another one, and read the result.
async fn pick(address: SocketAddr, fixture: &Fixture) {
    let url = settings_runtime_url(address, "/settings/v2");
    let client = reqwest::Client::new();
    let snapshot = |url: reqwest::Url| {
        let client = client.clone();
        async move { client.get(url).send().await.unwrap().json::<Value>().await.unwrap() }
    };
    let before = snapshot(url.clone()).await;
    assert_eq!(before["settings"]["codex"]["voice"], "cove");
    assert_eq!(before["allowed_voices"], json!(["cove", "maple"]));
    assert_eq!(voice_requests(fixture), [1, 0]);
    let receipt = client
        .patch(url.clone())
        .json(&json!({"version":2,"settings":{"codex":{"voice":"maple"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), reqwest::StatusCode::OK);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"version":2,"restart_pending":false})
    );
    // An unlisted voice is refused before ChatGPT sees it.
    let refused = client
        .patch(url.clone())
        .json(&json!({"version":2,"settings":{"codex":{"voice":"ember"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    let after = snapshot(url).await;
    assert_eq!(after["settings"]["codex"]["voice"], "maple");
    assert_eq!(voice_requests(fixture), [1, 1]);
}

/// The trace rows named `name`, without their envelope fields.
fn events(path: &std::path::Path, name: &str) -> Vec<Value> {
    trace(path)
        .into_iter()
        .filter(|row| row["event"] == name)
        .map(|mut row| {
            let fields = row.as_object_mut().unwrap();
            for envelope in ["event", "elapsed_ms", "provider_auth_mode"] {
                fields.remove(envelope);
            }
            row
        })
        .collect()
}

/// How many account voice reads and writes reached the app server.
fn voice_requests(fixture: &Fixture) -> [usize; 2] {
    let requests = fixture.peer.requests.lock().unwrap();
    [READ, WRITE].map(|method| requests.iter().filter(|request| request["method"] == method).count())
}
