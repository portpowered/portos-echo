//! Serve the catalog replay's JSON-RPC lines from one embedded generation: stdin in, stdout out.
use echo_codex::{
    codex_protocol::{Message, RequestId},
    codex_rpc::RpcError,
    codex_supervisor::{Supervisor, SupervisorConfig},
};
use echo_codex_embed::Embedded;
use serde_json::{Value, json};
use std::{
    error::Error,
    io::{BufRead, Write},
    path::{Path, PathBuf},
};
use tokio::sync::mpsc;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

pub fn run(config: &str) -> Result {
    let config: Value = serde_json::from_str(config)?;
    // The same schema `codex app-server generate-json-schema --experimental` writes.
    if let Some(directory) = config["schema"].as_str() {
        codex_app_server_protocol::generate_json_with_experimental(Path::new(directory), true)?;
        return Ok(());
    }
    let home = PathBuf::from(config["home"].as_str().ok_or("missing home")?);
    let mut settings = SupervisorConfig::new(home);
    settings.config_overrides = serde_json::from_value(config["overrides"].clone())?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()?
        .block_on(Box::pin(relay(settings)))
}

async fn relay(settings: SupervisorConfig) -> Result {
    let mut supervisor = Supervisor::new_local(settings, Embedded)?;
    supervisor.start().await?;
    let (sender, mut lines) = mpsc::channel(16);
    let _reader = std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
            if sender.blocking_send(line).is_err() {
                break;
            }
        }
    });
    // The replay sends one client request at a time and answers each tool call it receives.
    let mut pending: Option<(Value, RequestId)> = None;
    loop {
        let io = supervisor.io()?;
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else { break };
                let message: Value = serde_json::from_str(&line)?;
                match (message.get("id"), message["method"].as_str()) {
                    // The embedded generation is initialized before it is ready.
                    (Some(id), Some("initialize")) => emit(&json!({"id": id, "result": {}}))?,
                    (None, Some("initialized")) => {}
                    (Some(id), Some(method)) if pending.is_none() => {
                        pending = Some((id.clone(), io.begin_request(method, &message["params"])?));
                    }
                    (Some(id), None) => {
                        let id: RequestId = serde_json::from_value(id.clone())?;
                        io.respond(&id, &message["result"])?;
                    }
                    _ => return Err(format!("unexpected relay input: {line}").into()),
                }
            }
            output = async {
                match &pending {
                    Some((_, id)) => Err(io.wait_reply(id).await),
                    None => Ok(io.next_event().await),
                }
            } => match output {
                Err(reply) => {
                    let (id, _) = pending.take().ok_or("reply without a request")?;
                    match reply {
                        Ok(result) => emit(&json!({"id": id, "result": result}))?,
                        // The embedded transport keeps a remote error's code, never its text.
                        Err(RpcError::Remote(code) | RpcError::RemoteTransient(code)) => {
                            emit(&json!({"id": id, "error": {"code": code}}))?;
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                Ok(event) => match event? {
                    Message::Request { id, method, params } => {
                        emit(&json!({"id": id, "method": method, "params": params}))?;
                    }
                    Message::Notification { raw, .. } => emit(&raw)?,
                    Message::Response { .. } | Message::Failure { .. } => {}
                },
            },
        }
    }
    supervisor.shutdown().await?;
    Ok(())
}

fn emit(value: &Value) -> Result {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{value}")?;
    out.flush()?;
    Ok(())
}
