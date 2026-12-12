//! T3 stdin driver: production settings owner and pack lifetime, no voice/provider.
use echo_bridge::{bridge_settings::SettingsHost, bridge_voice::SettingsService};
use echo_config::{BridgeConfig, HomeConfig, SettingsOverlay};
use echo_contracts::secret::Secret;
use echo_screen_contract::{
    UiState,
    mouth::MouthBatch,
    settings_v1::{LinkStatusV1, PromptTextsV1},
};
use echo_screen_server::{ScreenServer, WifiRelay, serve_with_wifi};
use serde_json::{Value, json};
use std::{error::Error, io::Write, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc,
    time::Instant,
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type Input = tokio::io::Lines<BufReader<tokio::io::Stdin>>;
const BASE: &str = "[echo]\nhost='127.0.0.1'\n[live]\nvoice='ember'\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n";

fn emit(value: &Value) -> Result {
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

fn path(value: &Value, key: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(value[key].as_str().ok_or("missing path")?))
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    if run().await.is_err() {
        let _ = std::io::stderr().write_all(b"pack fixture failed\n");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

async fn run() -> Result {
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let start: Value = serde_json::from_str(&input.next_line().await?.ok_or("missing start")?)?;
    let home = path(&start, "home")?;
    let ca = path(&start, "ca")?;
    let gallery_peer = start["gallery_peer"].as_str().map(str::parse).transpose()?;
    let (owner, mut server, states) = open(home.clone(), gallery_peer.is_some()).await?;
    if let Some(peer) = gallery_peer
        && !server.set_pack_gallery_test_peer(peer)
    {
        return Err("invalid gallery peer".into());
    }
    let _jobs = server.install_configured_packs(home, Some(ca), vec![]);
    emit(&json!({"ready":server.bound_addr.port()}))?;
    let (result, completion) = owner
        .scope(
            async {
                let result = drive(&mut server, states, &mut input).await;
                server.shutdown().await?;
                result
            },
            || LinkStatusV1::Unconfigured,
        )
        .await;
    result?;
    emit(&json!({"stopped":true,"restart_requested":completion.restart_requested}))
}

async fn open(home: PathBuf, wifi_enabled: bool) -> Result<(SettingsService, ScreenServer, mpsc::Sender<UiState>)> {
    let mut base = BridgeConfig::from_toml_str(BASE)?;
    base.home = Some(HomeConfig {
        dir: home,
        agent_tools: echo_config::AgentTools::default(),
    });
    let host = SettingsHost::open(
        base,
        SettingsOverlay::default(),
        PromptTextsV1 {
            voice: echo_config::LIVE_INSTRUCTIONS.into(),
            runner: echo_config::RUNNER_INSTRUCTIONS.into(),
        },
        vec![],
    )?;
    let (owner, send) = SettingsService::resume(Box::new(host));
    let (states, receiver) = mpsc::channel(32);
    let server = serve_with_wifi(
        "127.0.0.1:0".parse()?,
        Secret::new("synthetic-pack-pair".into()),
        receiver,
        Some(send),
        false,
        wifi_enabled.then(|| WifiRelay::new(|body| std::future::ready(wifi(&body)))),
    )
    .await?;
    Ok((owner, server, states))
}

fn wifi(body: &[u8]) -> Option<Vec<u8>> {
    let request: Value = serde_json::from_slice(body).ok()?;
    let data = match request["data"]["op"].as_str()? {
        "status" => json!({"version":1,"op":"status","ok":true,"reachable":true}),
        "scan" => json!({"version":1,"op":"scan","ok":true,"networks":[]}),
        _ => return None,
    };
    serde_json::to_vec(&json!({"type":"wifi-result","data":data})).ok()
}

/// `send` never waits: an instant when another request holds the server's
/// core also reads 0. The bridge's next batch follows within milliseconds;
/// here the one batch is offered again until a stream takes it. No stream
/// asking for lip sync is a real 0 and answers at once.
async fn offer_mouth(server: &ScreenServer, batch: &MouthBatch) -> usize {
    let sender = server.mouth();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let taken = sender.send(batch);
        if taken > 0 || sender.wanted() == Some(false) || Instant::now() >= deadline {
            return taken;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn drive(server: &mut ScreenServer, states: mpsc::Sender<UiState>, input: &mut Input) -> Result {
    loop {
        tokio::select! {
            line = input.next_line() => {
                let Some(line) = line? else { return Err("unexpected eof".into()); };
                let command: Value = serde_json::from_str(&line)?;
                if command["stop"] == true { return Ok(()); }
                if command["revoke"] == true {
                    server.revoke_pairing().await?;
                    emit(&json!({"revoked":true}))?;
                    continue;
                }
                if command["drain"] == true {
                    server.shutdown_gracefully().await?;
                    return Ok(());
                }
                if let Some(a2ui) = command.get("a2ui") {
                    // One A2UI message and the replay it leaves, as the bridge sends them.
                    let message = serde_json::from_value(a2ui["message"].clone())?;
                    let replay: Vec<_> = serde_json::from_value(a2ui["replay"].clone())?;
                    emit(&json!({"a2ui":server.a2ui().send(&message, &replay).await?}))?;
                    continue;
                }
                if let Some(batch) = command.get("mouth") {
                    // A lip-sync batch, as the bridge offers one: how many streams took it.
                    let taken = offer_mouth(server, &serde_json::from_value(batch.clone())?).await;
                    emit(&json!({"mouth":taken}))?;
                    continue;
                }
                states.send(serde_json::from_value(command["state"].clone())?).await?;
                emit(&json!({"sent":true}))?;
            }
            action = server.actions.recv() => {
                emit(&json!({"action":action.ok_or("action channel closed")?}))?;
            }
            message = server.a2ui_messages.recv() => {
                emit(&json!({"page":message.ok_or("a2ui channel closed")?}))?;
            }
        }
    }
}
