use super::*;
use serde_json::{Value, json};

/// Caption toggles write only the changed `[screen]` leaves and apply on restart.
#[tokio::test]
async fn t3_settings_v2_caption_toggles_write_sparse_screen_leaves() {
    let fixture = Fixture::open().await;
    let overlay_file = fixture.path("settings.toml");
    let url = fixture.url("/settings/v2");
    let before = snapshot_v2(&fixture, &url).await;
    assert_eq!(
        before["settings"]["screen"],
        json!({"captions": true, "caption_readings": "auto", "clock": true})
    );
    let patch = |screen: Value| json!({"version": 2, "settings": {"screen": screen}});
    for screen in [
        json!({}),
        json!({"captions": null}),
        json!({"captions": "false"}),
        json!({"caption_readings": "on"}),
        json!({"caption_readings": "Off"}),
        json!({"caption_linger_ms": 100}),
        json!({"clock": null}),
        json!({"clock": "off"}),
    ] {
        assert_empty_refusal(fixture.client.patch(&url).json(&patch(screen)), StatusCode::BAD_REQUEST).await;
    }
    assert!(!overlay_file.exists());

    // Saving the value already in effect writes the leaf but needs no restart.
    let saved = save(&fixture, &url, patch(json!({"captions": true}))).await;
    assert_eq!(saved, json!({"version": 2, "restart_pending": false}));
    assert_eq!(
        fs::read_to_string(&overlay_file).unwrap(),
        "[screen]\ncaptions = true\n"
    );

    let saved = save(&fixture, &url, patch(json!({"captions": false}))).await;
    assert_eq!(saved, json!({"version": 2, "restart_pending": true}));
    assert_eq!(
        fs::read_to_string(&overlay_file).unwrap(),
        "[screen]\ncaptions = false\n"
    );
    let saved = save(&fixture, &url, patch(json!({"caption_readings": "off"}))).await;
    assert_eq!(saved, json!({"version": 2, "restart_pending": true}));
    assert_eq!(
        fs::read_to_string(&overlay_file).unwrap(),
        "[screen]\ncaption_readings = \"off\"\ncaptions = false\n"
    );
    let mut expected = before;
    expected["settings"]["screen"] = json!({"captions": false, "caption_readings": "off", "clock": true});
    expected["restart_pending"] = json!(true);
    assert_eq!(snapshot_v2(&fixture, &url).await, expected);
    owner_only(&overlay_file);
    fixture.close().await;
}

/// The clock writes its `[screen]` leaf and needs no restart: the screen
/// server shows or hides it at once.
#[tokio::test]
async fn t3_settings_v2_clock_saves_without_a_restart() {
    let fixture = Fixture::open().await;
    let overlay_file = fixture.path("settings.toml");
    let url = fixture.url("/settings/v2");
    let before = snapshot_v2(&fixture, &url).await;
    let body = json!({"version": 2, "settings": {"screen": {"clock": false}}});
    let saved = save(&fixture, &url, body).await;
    assert_eq!(saved, json!({"version": 2, "restart_pending": false}));
    assert_eq!(fs::read_to_string(&overlay_file).unwrap(), "[screen]\nclock = false\n");
    let mut expected = before;
    expected["settings"]["screen"]["clock"] = json!(false);
    assert_eq!(snapshot_v2(&fixture, &url).await, expected);
    owner_only(&overlay_file);
    fixture.close().await;
}

async fn save(fixture: &Fixture, url: &str, body: Value) -> Value {
    let response = fixture.client.patch(url).json(&body).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}
