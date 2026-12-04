use codex_app_server_client::InProcessAppServerClient;
use codex_app_server_protocol::ClientRequest;
use codex_protocol::ThreadId;
use echo_codex::{ThreadSettings, codex_rpc::RpcError, codex_supervisor::ExecEnvironment};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::time::timeout;

const DEADLINE: Duration = Duration::from_secs(10);

/// Inspect the prepared planner using an isolated, empty Codex home. With
/// `exec`, the environment is registered as on the Echo but never connected.
///
/// # Errors
/// Reports startup, projection, timeout or shutdown failure.
pub async fn tool_declarations(
    home: &Path,
    (overrides, exec): (Vec<(String, String)>, Option<ExecEnvironment>),
    settings: ThreadSettings,
    model: &str,
) -> Result<Vec<Value>, RpcError> {
    let client = timeout(
        DEADLINE,
        Box::pin(crate::startup::start(home, home, (overrides, exec), 16)),
    )
    .await
    .map_err(|_| RpcError::Disconnected)??;
    let result = timeout(DEADLINE, declarations(&client, settings, model))
        .await
        .map_err(|_| RpcError::Disconnected);
    client.shutdown().await.map_err(|_| RpcError::Disconnected)?;
    result?
}

async fn declarations(
    client: &InProcessAppServerClient,
    settings: ThreadSettings,
    model: &str,
) -> Result<Vec<Value>, RpcError> {
    let mut params = serde_json::to_value(settings).map_err(|_| RpcError::Malformed)?;
    params["model"] = model.into();
    let request: ClientRequest = serde_json::from_value(json!({"method":"thread/start","id":1,"params":params}))
        .map_err(|_| RpcError::Malformed)?;
    let reply = client
        .request(request)
        .await
        .map_err(|_| RpcError::Disconnected)?
        .map_err(|_| RpcError::Malformed)?;
    let id = reply["thread"]["id"].as_str().ok_or(RpcError::Malformed)?;
    let id = ThreadId::from_string(id).map_err(|_| RpcError::Malformed)?;
    client.echo_tool_declarations(id).await.map_err(|_| RpcError::Malformed)
}
