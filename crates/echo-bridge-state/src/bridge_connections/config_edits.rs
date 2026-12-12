//! The saved connections and the Echo's `ChatGPT` connector settings as the
//! app server's config edits. Each call writes them at its start
//! (`bridge_codex`), and the owner writes them again around a device-side
//! sign-in with the phone's callback URL.
use echo_codex::codex_connections::{AppEntry, McpServerEntry, batch_write_params};
use echo_config::{BridgeConfig, Connection, LiveMode};
use serde_json::Value;

/// `ChatGPT` connectors whose namespaces a call declares even before they are
/// linked, so linking one during the call needs only a refresh.
pub const CURATED_APPS: [&str; 4] = ["Gmail", "Google Calendar", "Google Drive", "Notion"];

/// The `config/batchWrite` params for the saved connections and, with
/// `ChatGPT` sign-in, the Echo's `ChatGPT` connector settings. A refused list
/// renders as none.
#[must_use]
pub fn config_edits(config: &BridgeConfig, callback_url: Option<&str>, port: u16) -> Value {
    let servers: Vec<McpServerEntry> = config
        .saved_connections()
        .unwrap_or_default()
        .iter()
        .map(server_entry)
        .collect();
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
    batch_write_params(&servers, apps.as_deref(), callback_url, port)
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
