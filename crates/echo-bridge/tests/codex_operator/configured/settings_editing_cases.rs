use super::settings_fixture::{settings_runtime_patch, settings_runtime_url};
use serde_json::json;
use std::{net::SocketAddr, path::Path};

pub(super) fn seed_settings(home: &Path) -> echo_config::SettingsOverlay {
    std::fs::create_dir_all(home.join("prompts")).unwrap();
    std::fs::write(home.join("prompts/voice.md"), "admitted voice").unwrap();
    std::fs::write(home.join("prompts/runner.md"), "admitted runner").unwrap();
    let overlay = echo_config::SettingsOverlay::from_toml_str("[agent]\ndaily_request_cap = 8\n").unwrap();
    std::fs::write(home.join("settings.toml"), overlay.to_toml_string().unwrap()).unwrap();
    overlay
}

pub(crate) async fn settings_runtime_requests(address: SocketAddr, home: &Path) {
    settings_runtime_snapshot(address).await;
    let client = reqwest::Client::new();
    let url = settings_runtime_url(address, "/settings/v1");
    settings_runtime_saves(address, home, &client, &url).await;
}

async fn settings_runtime_snapshot(address: SocketAddr) {
    let client = reqwest::Client::new();
    let mut url = settings_runtime_url(address, "/settings/v1");
    url.set_query(None);
    assert_eq!(
        client.get(url.as_str()).send().await.unwrap().status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    url.set_query(Some("token=synthetic-screen-pair"));
    for _ in 0..2 {
        let snapshot: serde_json::Value = client.get(url.as_str()).send().await.unwrap().json().await.unwrap();
        assert_eq!(snapshot["link_status"], "unconfigured");
        assert_eq!(
            snapshot["prompts"],
            json!({"voice":"admitted voice","runner":"admitted runner"})
        );
        assert_eq!(snapshot["settings"]["agent"]["daily_request_cap"], "8");
    }
}

async fn settings_runtime_saves(address: SocketAddr, home: &Path, client: &reqwest::Client, url: &reqwest::Url) {
    assert_eq!(
        settings_runtime_patch(address, json!({"agent":{"daily_request_cap":"8"}})).await,
        json!({"version":1,"restart_pending":false})
    );
    let previous = std::fs::read(home.join("settings.toml")).unwrap();
    let invalid = client
        .post(url.as_str())
        .json(&json!({"version":1,"settings":{"agent":{"max_tool_calls":33}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(std::fs::read(home.join("settings.toml")).unwrap(), previous);
    let prompt = client
        .post(settings_runtime_url(address, "/settings/v1/prompts/voice"))
        .json(&json!({"version":1,"text":"saved voice\n"}))
        .send()
        .await
        .unwrap();
    assert_eq!(prompt.status(), reqwest::StatusCode::OK);
    assert_eq!(
        prompt.json::<serde_json::Value>().await.unwrap(),
        json!({"version":1,"restart_pending":false})
    );
    assert_eq!(
        std::fs::read_to_string(home.join("prompts/voice.md")).unwrap(),
        "saved voice\n"
    );
}
