//! The saved connections and the Echo's `ChatGPT` connector settings as the
//! app server's config edits. Each call writes them at its start
//! (`bridge_codex`), and the owner writes them again around a device-side
//! sign-in with the phone's callback URL.
use super::{
    fixed_name::Callback,
    signin::keys::{Keys, render},
};
use echo_codex::codex_connections::{AppEntry, McpServerEntry, batch_write_params};
use echo_config::{BridgeConfig, Connection, LiveMode};
use serde_json::{Value, json};

/// `ChatGPT` connectors whose namespaces a call declares even before they are
/// linked, so linking one during the call needs only a refresh.
pub const CURATED_APPS: [&str; 4] = ["Gmail", "Google Calendar", "Google Drive", "Notion"];

/// The `config/batchWrite` params for the saved connections and, with
/// `ChatGPT` sign-in, the Echo's `ChatGPT` connector settings. A refused list
/// renders as none.
#[must_use]
pub fn config_edits(config: &BridgeConfig, callback_url: Option<&str>, port: u16) -> Value {
    let keys = crate::bridge_state::private_dir().map(|private| Keys::new(&private));
    let callback = callback_url.map(|url| Callback {
        url: url.to_owned(),
        document: None,
    });
    edits(config, callback.as_ref(), port, keys.as_ref())
}

/// The same params with the client ids of the user's own apps read from `keys`.
pub(super) fn edits(config: &BridgeConfig, callback: Option<&Callback>, port: u16, keys: Option<&Keys>) -> Value {
    let saved = config.saved_connections().unwrap_or_default();
    let servers: Vec<McpServerEntry> = saved.iter().map(server_entry).collect();
    let apps: Option<Vec<AppEntry>> = (config.live.mode == LiveMode::Chatgpt).then(|| {
        config
            .saved_chatgpt_apps()
            .unwrap_or_default()
            .iter()
            .map(|app| AppEntry {
                id: app.id.clone(),
                enabled: app.enabled,
                approval_mode: app.approval.codex_mode(),
            })
            .collect()
    });
    let url = callback.map(|callback| callback.url.as_str());
    let mut params = batch_write_params(&servers, apps.as_deref(), url, port);
    let Some(edits) = params["edits"].as_array_mut() else {
        return params;
    };
    // The app server keeps a value until it is told to drop it, and a sign-in
    // must not find what the one before it left: null clears.
    if url.is_none() {
        edits.push(replace("mcp_oauth_callback_url", None));
    }
    let document = callback.and_then(|callback| callback.document.as_deref());
    edits.push(replace("mcp_oauth_client_metadata_url", document));
    if let Some(servers) = edits
        .iter_mut()
        .filter(|edit| edit["keyPath"] == "mcp_servers")
        .find_map(|edit| edit["value"].as_object_mut())
    {
        for connection in &saved {
            if let Some(entry) = servers.get_mut(&connection.name) {
                render(connection, keys, entry);
            }
        }
    }
    params
}

fn replace(key: &str, value: Option<&str>) -> Value {
    json!({"keyPath": key, "mergeStrategy": "replace", "value": value})
}

fn server_entry(connection: &Connection) -> McpServerEntry {
    McpServerEntry {
        name: connection.name.clone(),
        url: connection.url.clone(),
        client_id: connection.client_id.clone(),
        scopes: connection.scopes.clone(),
        enabled_tools: connection.enabled_tools.clone(),
        approval_mode: connection.approval.codex_mode(),
    }
}
