//! T3: the page discovers its character after a quiet player is already connected.
//! Port OS drops previous samples on replacement. It needs a new full report.
use super::*;
use echo_bridge_endpoint::{bridge_a2ui::A2ui, bridge_endpoint::ScreenCommands};
use echo_bridge_world::{
    bridge_presentation::Presentation,
    faces::{Art, Faces},
};

#[tokio::test(start_paused = true)]
async fn t3_endpoint_republishes_the_idle_player_after_a_pack_load() {
    bridge_mcp::drive(async {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home).await;
        let mut gateway = Gateway::open(&mock).await;
        let (service, send) = Settings::configured(home, &mock, &gateway, Some(false));
        let token = grant.grant.clone();
        let mut settings = Settings::serve_with_owner(send, |done, server| {
            let service = service.with_screen_commands(|| {
                let faces = Faces::new(
                    Presentation::new(None),
                    Trace::open(&home.join("faces"), "api_key").unwrap(),
                    Art::Pack(server.emotes()),
                );
                let ui = A2ui::new(server.a2ui(), 300).with_player(server.player());
                ScreenCommands::new(Some(ui), Some(faces))
            });
            tokio::spawn(async move {
                let (stopped, _) = service
                    .scope_with_grant(done, || token.link_status(), || Some(token.clone()))
                    .await;
                stopped.unwrap();
            })
        })
        .await;
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        setup_tests::state_reports(&mock, 1).await;
        setup_tests::wait_event(home, "endpoint.route").await;
        select_pack(&mut settings, home.join("settings")).await;
        let until = Instant::now() + Duration::from_secs(4);
        let report = loop {
            if let Some(body) = state_after_replacement(&mock) {
                break body;
            }
            assert!(Instant::now() < until, "waiting for state after a new declaration");
            advance(Duration::from_millis(10)).await;
        };
        assert_eq!(projected(&report)["assistant"]["state"], "IDLE");
        let attributes = report["payload"]["items"][0]["attributes"].as_array().unwrap();
        let sample = |name: &str| &attributes.iter().find(|attr| attr["name"] == name).unwrap()["value"];
        assert_eq!(sample("playback-state"), &json!({"value":"STOPPED"}));
        assert_eq!(sample("now-playing"), &json!({"active":false}));
        check_idle_refresh(&mock).await;
        settings.close().await;
        grant.close().await;
    })
    .await;
}

// A quiet Show has no progress events, and Port OS cannot pull a fresh
// sample. Verify that a push reaches it within the 30 s freshness window.
async fn check_idle_refresh(mock: &Mock) {
    let count = || {
        let state = mock.state.lock().unwrap();
        state
            .requests
            .iter()
            .filter_map(|request| request.json.as_ref())
            .filter(|body| body["header"]["name"] == "attribute-report" && body["context"].is_null())
            .count()
    };
    let start = count();
    // The test clock is paused but the loopback socket still needs to
    // deliver the previous acknowledgement and the next report.
    let until = Instant::now() + Duration::from_secs(28);
    while count() == start {
        assert!(Instant::now() < until, "idle player sample expired");
        advance(Duration::from_millis(10)).await;
    }
    assert_eq!(count(), start + 1);
}

async fn select_pack(settings: &mut Settings, home: std::path::PathBuf) {
    let folder = home.join("screens/local");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("pack.json"),
        r#"{"format":1,"name":"local","version":"1.0.0","character":{"rest":"rest.png",
            "emotes":{"happy":{"webm":"happy.webm","mode":"once"}}}}"#,
    )
    .unwrap();
    fs::write(folder.join("rest.png"), "generated-rest").unwrap();
    fs::write(folder.join("happy.webm"), "generated-clip").unwrap();
    let _jobs = settings.server.install_configured_packs(home, None, vec![]);
    let response = settings
        .client
        .post(settings.actions.replace("/settings/v2?", "/screen-packs/v1/selection?"))
        .json(&json!({"version":1,"screen_pack":"local"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(settings.server.emotes().draws("happy").await);
}

fn state_after_replacement(mock: &Mock) -> Option<Value> {
    let state = mock.state.lock().unwrap();
    let mut replacements = 0;
    for request in state.requests.iter().filter(|request| request.path == "/messages") {
        let Some(body) = &request.json else { continue };
        match body["header"]["name"].as_str() {
            Some("route-discovery-report") => replacements += 1,
            Some("attribute-report") if replacements >= 2 && body["context"].is_null() => {
                assert_eq!(request.status, Some(202));
                return Some(body.clone());
            }
            _ => {}
        }
    }
    None
}
