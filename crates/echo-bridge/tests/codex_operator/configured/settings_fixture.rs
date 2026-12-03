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

pub(crate) fn settings_runtime_url(address: SocketAddr, path: &str) -> reqwest::Url {
    let mut url = reqwest::Url::parse("http://127.0.0.1").unwrap();
    url.set_port(Some(address.port())).unwrap();
    url.set_path(path);
    url.set_query(Some("token=synthetic-screen-pair"));
    url
}
pub(crate) async fn settings_runtime_patch(address: SocketAddr, settings: serde_json::Value) -> serde_json::Value {
    let response = reqwest::Client::new()
        .post(settings_runtime_url(address, "/settings/v1"))
        .json(&json!({"version":1,"settings":settings}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    response.json().await.unwrap()
}
