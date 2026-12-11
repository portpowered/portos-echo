//! Screen lifetime tests, kept apart so `bridge_screen.rs` stays under 500 lines.
use super::*;

fn pack_config(home: &tempfile::TempDir, packs: Vec<echo_config::ScreenPackDownload>) -> echo_config::BridgeConfig {
    let base = echo_config::BridgeConfig::from_toml_str(
        "[echo]\nhost='127.0.0.1'\n[live]\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n",
    ).unwrap();
    let pairing = home.path().join("pairing.txt");
    std::fs::write(&pairing, "synthetic-screen-pair").unwrap();
    echo_config::BridgeConfig {
        home: Some(echo_config::HomeConfig {
            dir: home.path().into(),
            agent_tools: echo_config::AgentTools::default(),
        }),
        screen: ScreenConfig {
            listen: ([127, 0, 0, 1], 0).into(),
            pairing_token_file: pairing,
            packs,
            mouth_delay_ms: 200,
            captions: true,
            caption_readings: echo_config::CaptionReadings::Auto,
            caption_linger_ms: 2500,
            surface_idle_seconds: 300,
            clock: true,
        },
        ..base
    }
}

/// T3: configured pack failure is isolated from the real screen listener.
#[tokio::test]
async fn t3_screen_pack_missing_ca_reports_safely_and_keeps_screen_serving() {
    let home = tempfile::tempdir().unwrap();
    let config = pack_config(
        &home,
        vec![echo_config::ScreenPackDownload {
            url: "https://127.0.0.1/pack".into(),
            sha256: "0".repeat(64),
        }],
    );
    let path = home.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let mut screen = Screen::bind(Some(&config.screen)).await.unwrap();
    screen.download_packs(Some(&config), &trace);
    screen.pack_results.take().unwrap().await.unwrap();
    let row: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(row["event"], "screen.pack_download");
    assert_eq!(row["installed"], serde_json::Value::Null);
    assert_eq!(row["reason"], "configured CA bundle unavailable");
    screen.ready().unwrap();
    screen.flush().await.unwrap();
    let base = "http://127.0.0.1";
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{base}:{}/screen.css", screen.address().unwrap().port()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    screen.close().await.unwrap();
    assert!(!home.path().join("screens").exists());
}

/// T3: locally installed data is available without configuring a download.
#[tokio::test]
async fn t3_screen_pack_empty_pins_mount_local_files_without_downloads() {
    let home = tempfile::tempdir().unwrap();
    let config = pack_config(&home, vec![]);
    let pack = home.path().join("screens/local");
    std::fs::create_dir_all(&pack).unwrap();
    std::fs::write(
        pack.join("pack.json"),
        br#"{"format":1,"name":"local","version":"0.1.0","character":{"rest":"rest.png"}}"#,
    )
    .unwrap();
    std::fs::write(pack.join("rest.png"), "synthetic-local-rest").unwrap();
    let path = home.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let mut screen = Screen::bind(Some(&config.screen)).await.unwrap();
    screen.download_packs(Some(&config), &trace);
    screen.pack_results.take().unwrap().await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"");
    let base = "http://127.0.0.1";
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!(
            "{base}:{}/screen-packs/v1/local/rest.png?token=synthetic-screen-pair",
            screen.address().unwrap().port()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), "synthetic-local-rest");
    screen.ready().unwrap();
    screen.flush().await.unwrap();
    screen.close().await.unwrap();
}

/// T3: what the page reports of its stage reaches the trace, every row
/// written before the screen closes.
#[tokio::test]
async fn t3_screen_stage_reports_become_trace_rows_written_before_close() {
    let home = tempfile::tempdir().unwrap();
    let config = pack_config(&home, vec![]);
    let path = home.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let mut screen = Screen::bind(Some(&config.screen)).await.unwrap();
    screen.trace_stage(&trace);
    let base = "http://127.0.0.1";
    let url = format!(
        "{base}:{}/_screen/stage?token=synthetic-screen-pair",
        screen.address().unwrap().port()
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for body in [
        r#"{"event":"requested","frame":"emotion","showing":"emotion","clip":"face-angry.webm","part":"rise"}"#,
        r#"{"event":"failed","frame":"emotion","showing":"emotion","clip":"face-angry.webm","reason":"error","detail":"4"}"#,
    ] {
        let response = client
            .post(&url)
            .header("Content-Type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    }
    screen.close().await.unwrap();
    let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let face = |stage: &str| {
        serde_json::json!({
            "event": "screen.stage", "provider_auth_mode": "api_key", "stage": stage,
            "frame": "emotion", "showing": "emotion", "clip": "face-angry.webm",
        })
    };
    let mut requested = face("requested");
    requested["part"] = "rise".into();
    let mut failed = face("failed");
    failed["reason"] = "error".into();
    failed["detail"] = "4".into();
    let without_time = |mut row: serde_json::Value| {
        row.as_object_mut().unwrap().remove("elapsed_ms");
        row
    };
    assert_eq!(
        rows.into_iter().map(without_time).collect::<Vec<_>>(),
        [requested, failed]
    );
}

#[tokio::test]
async fn bridge_relink_confirmed_publication_keeps_projection_and_queue_failure() {
    let (send, mut receive) = mpsc::channel(1);
    let screen = Screen {
        mute: Arc::default(),
        server: None,
        actions: None,
        a2ui: None,
        a2ui_task: None,
        self_view: None,
        pack_results: None,
        stage: None,
        presentation: Presentation::new(Some(send)),
        approvals: approval::Approvals::default(),
    };
    let overlay = UiState::Error {
        message: "MCP link".into(),
        relink: true,
    };
    screen.presentation.overlay(Some(overlay.clone())).unwrap();
    assert_eq!(receive.try_recv().unwrap(), overlay);
    screen.publish_confirmed(failure_state(true)).await.unwrap();
    assert_eq!(receive.try_recv().unwrap(), overlay);
    screen.presentation.muted(true).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
    screen.publish_confirmed(failure_state(true)).await.unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Muted);
    screen.presentation.muted(false).unwrap();
    assert_eq!(receive.try_recv().unwrap(), overlay);
    screen.presentation.overlay(None).unwrap();
    assert_eq!(
        receive.try_recv().unwrap(),
        UiState::Ready {
            message: "Echo Live ready".into()
        }
    );
    screen.publish_confirmed(failure_state(false)).await.unwrap();
    assert_eq!(screen.publish_confirmed(failure_state(true)).await, Err(Error::Screen));
    assert_eq!(receive.try_recv().unwrap(), failure_state(false));
    drop(receive);
    assert_eq!(screen.publish_confirmed(failure_state(true)).await, Err(Error::Screen));
}

/// Plan Task 13: a mic mute takes the camera preview off every page.
#[tokio::test]
async fn self_view_cleared_on_mute() {
    let home = tempfile::tempdir().unwrap();
    let config = pack_config(&home, vec![]);
    let mut trace = Trace::open(&home.path().join("trace.jsonl"), "api_key").unwrap();
    let mut screen = Screen::bind(Some(&config.screen)).await.unwrap();
    let a2ui = screen.a2ui().unwrap();
    let shutter = Arc::new(tokio::sync::watch::channel(echo_camera::Shutter::Open).0);
    a2ui.attach_shutter(Arc::new(move || shutter.subscribe()));
    screen.self_view = Some(forward_self_view(screen.server.clone().unwrap(), a2ui.self_view()));
    screen.ready().unwrap();
    screen.flush().await.unwrap();
    let shown = a2ui
        .call_tool("show_self_view", &serde_json::json!({"visible":true}))
        .await;
    assert!(!shown.unwrap().is_error);
    let base = "http://127.0.0.1";
    let url = format!(
        "{base}:{}/events?token=synthetic-screen-pair",
        screen.address().unwrap().port()
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut events = client.get(url).send().await.unwrap();
    let mut pending = String::new();
    // The next screen frame on the stream; other events are skipped.
    let mut frame = async || loop {
        if let Some(end) = pending.find("\n\n") {
            let event: String = pending.drain(..end + 2).collect();
            if let Some(data) = event.strip_prefix("data: ") {
                break serde_json::from_str::<serde_json::Value>(data.trim()).unwrap();
            }
            continue;
        }
        let chunk = events.chunk().await.unwrap().unwrap();
        pending.push_str(&String::from_utf8_lossy(&chunk));
    };
    let corner = serde_json::json!({"visible":true,"corner":"bottom_right","size":"small"});
    while frame().await.get("self_view") != Some(&corner) {}
    screen
        .observe(&echo_link::LinkEvent::<()>::Mute(true), &mut trace)
        .unwrap();
    assert_eq!(*a2ui.self_view().borrow(), None);
    // The muted face shows with the preview gone.
    loop {
        let next = frame().await;
        if next["state"]["state"] == "muted" && next.get("self_view").is_none() {
            break;
        }
    }
    screen.close().await.unwrap();
}
