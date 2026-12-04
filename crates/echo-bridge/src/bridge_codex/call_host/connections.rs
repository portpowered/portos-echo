//! The saved connections rendered into the app server's config at each call's
//! start (MCP connections plan, Task 3), before `thread/start`.
use crate::{Error, bridge_trace::ToolTrace};
use echo_codex::{
    DynamicTool, ThreadSettings,
    codex_connections::{McpServerEntry, batch_write_params},
    codex_io::RpcIo,
};
use echo_config::{Connection, connection_catalog};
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
    let servers: Vec<McpServerEntry> = saved.iter().map(server_entry).collect();
    write_connections(io, &servers, None, config.connections.codex_callback_port).await?;
    let names: BTreeSet<String> = connection_catalog()
        .iter()
        .map(|entry| entry.name.clone())
        .chain(saved.into_iter().map(|connection| connection.name))
        .collect();
    if let Some(trace) = trace {
        trace.connections(names.clone());
    }
    Ok(settings.with_connections(&names.into_iter().collect::<Vec<_>>()))
}

/// Replace the app server's `mcp_servers` (and its MCP OAuth keys), then
/// reload so loaded threads see the change. A callback URL is given only
/// while a sign-in waits for the phone.
///
/// # Errors
/// The app server's refusal or a transport failure.
pub(crate) async fn write_connections<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    servers: &[McpServerEntry],
    callback_url: Option<&str>,
    port: u16,
) -> Result<(), Error> {
    let params = batch_write_params(servers, callback_url, port);
    for (method, params) in [
        ("config/batchWrite", params),
        ("config/mcpServer/reload", serde_json::Value::Null),
    ] {
        let request = io
            .begin_request(method, &params)
            .map_err(crate::bridge_codex::rpc_error)?;
        io.wait_reply(&request).await.map_err(crate::bridge_codex::rpc_error)?;
    }
    Ok(())
}

pub(crate) fn server_entry(connection: &Connection) -> McpServerEntry {
    McpServerEntry {
        name: connection.name.clone(),
        url: connection.url.clone(),
        client_id: connection.client_id.clone(),
        scopes: connection.scopes.clone(),
        enabled_tools: connection.enabled_tools.clone(),
        approval_mode: connection.approval.codex_mode(),
    }
}
