//! The saved connections rendered into the app server's config at each call's
//! start (MCP connections plan, Task 3), before `thread/start`. With `ChatGPT`
//! sign-in the Echo's `ChatGPT` connector settings go with them (Task 11) and
//! the thread declares the connectors' namespaces direct too.
use crate::{Error, bridge_trace::ToolTrace};
use echo_codex::{
    DynamicTool, ThreadSettings,
    codex_connections::{AppEntry, McpServerEntry, batch_write_params},
    codex_io::RpcIo,
};
use echo_config::{BridgeConfig, ChatGptApp, Connection, LiveMode, connection_catalog};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tokio::io::{AsyncRead, AsyncWrite};

/// The call thread's settings. With a config (production), the saved
/// connections are written into the app server's config and reloaded first;
/// the thread then declares every catalog and saved name's namespace direct,
/// so a connection made during the call needs only a reload, and the call's
/// tool trace keeps those namespaces' rows content-free. An unreadable or
/// refused list renders as no connections.
///
/// # Errors
/// The app server's refusal or a transport failure.
pub(in crate::bridge_codex) async fn thread_settings<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    options: &crate::bridge_codex::Options<'_>,
    tools: Vec<DynamicTool>,
    trace: Option<&mut ToolTrace>,
) -> Result<ThreadSettings, Error> {
    let settings = ThreadSettings::new(tools).with_web_search(options.web_search.as_str());
    let Some(config) = options.connections else {
        return Ok(settings);
    };
    let saved = config.saved_connections().unwrap_or_default();
    write_connections(io, config_edits(config, None, config.connections.codex_callback_port)).await?;
    let apps = if config.live.mode == LiveMode::Chatgpt {
        let installed = request(io, "app/installed", json!({})).await.unwrap_or_default();
        declared_apps(&config.saved_chatgpt_apps().unwrap_or_default(), &installed)
    } else {
        Vec::new()
    };
    let names: BTreeSet<String> = connection_catalog()
        .iter()
        .map(|entry| entry.name.clone())
        .chain(saved.into_iter().map(|connection| connection.name))
        .collect();
    if let Some(trace) = trace {
        trace.connections(names.clone());
        if !apps.is_empty() {
            trace.note("call.apps_declared", apps_row(&apps));
        }
    }
    Ok(settings
        .with_connections(&names.into_iter().collect::<Vec<_>>())
        .with_apps(&apps))
}

/// `ChatGPT` connectors whose namespaces a call declares even before they are
/// linked, so linking one during the call needs only a refresh.
pub(crate) const CURATED_APPS: [&str; 4] = ["Gmail", "Google Calendar", "Google Drive", "Notion"];

/// The connector names a call declares: the curated ones, the Echo's saved
/// ones and every one `app/installed` reports, less those turned off here.
fn declared_apps(saved: &[ChatGptApp], installed: &Value) -> Vec<String> {
    let off = |id: &str| saved.iter().any(|app| app.id == id && !app.enabled);
    let installed = installed["apps"].as_array().into_iter().flatten().filter_map(|app| {
        let id = app["id"].as_str()?;
        let name = app["runtimeName"].as_str()?;
        (app["enabled"] != false && !off(id)).then(|| name.to_owned())
    });
    let mut names: Vec<String> = CURATED_APPS.iter().map(|name| (*name).to_owned()).collect();
    names.extend(
        saved
            .iter()
            .filter(|app| app.enabled)
            .map(|app| app.display_name.clone()),
    );
    names.extend(installed);
    names
}

/// Most app namespaces one `call.apps_declared` row lists, inside the trace's
/// 4096-byte row limit; `count` keeps the total.
const TRACED_APPS: usize = 64;

/// The `ChatGPT` connector namespaces a call declares, names only, as the
/// runner's tool rows spell them (`microsoft_outlook_email`), deduplicated in
/// declaration order. A wrong-service call is then diagnosed from the trace.
fn apps_row(apps: &[String]) -> Value {
    let mut namespaces: Vec<String> = Vec::new();
    for name in apps {
        let namespace = echo_codex::codex_connections::app_namespace(name);
        let short = namespace.trim_start_matches("mcp__codex_apps__").to_owned();
        if !namespaces.contains(&short) {
            namespaces.push(short);
        }
    }
    let count = namespaces.len();
    namespaces.truncate(TRACED_APPS);
    json!({"apps": namespaces, "count": count})
}

/// The `config/batchWrite` params for the saved connections and, with
/// `ChatGPT` sign-in, the Echo's `ChatGPT` connector settings. A refused list
/// renders as none.
pub(crate) fn config_edits(config: &BridgeConfig, callback_url: Option<&str>, port: u16) -> Value {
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

/// Write the edits into the app server's config, then reload so loaded
/// threads see the change.
///
/// # Errors
/// The app server's refusal or a transport failure.
async fn write_connections<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    edits: Value,
) -> Result<(), Error> {
    request(io, "config/batchWrite", edits).await?;
    request(io, "config/mcpServer/reload", Value::Null).await?;
    Ok(())
}

async fn request<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    method: &str,
    params: Value,
) -> Result<Value, Error> {
    let request = io
        .begin_request(method, &params)
        .map_err(crate::bridge_codex::rpc_error)?;
    io.wait_reply(&request).await.map_err(crate::bridge_codex::rpc_error)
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
