//! The Settings page's connections in the settings owner's loop: its requests,
//! its one-time page, and the restart a changed secret asks for.
use crate::{
    bridge_connections::{ConnectionDesk, ConnectionsOptions, Due, Refusal},
    bridge_settings::{openai_account::Account, settings_restart::Restart},
    bridge_trace::Trace,
};
use echo_config::BridgeConfig;
use echo_screen_contract::settings_v2::{ConnectionsV2, SettingsErrorV2, SettingsVersionV2};
use echo_screen_server::{ConnectionsRequest, SettingsReply, SettingsRequest};
use std::sync::Arc;
use tokio::sync::watch;

/// Absent without a home, which is where the saved list lives.
pub(super) struct PageConnections {
    desk: Option<ConnectionDesk>,
    secrets: watch::Receiver<u64>,
    trace: Option<Trace>,
}

/// What the loop has to do for the connections.
pub(super) enum Step {
    Desk(Due),
    Secrets,
}

impl PageConnections {
    pub(super) fn open(config: &BridgeConfig, account: Option<&Account>, trace: Option<Trace>) -> Self {
        let board = account.map_or_default(|account| account.connections().clone());
        let secrets = board.secrets();
        let desk = config.home.as_ref().map(|home| {
            // The directory the voice's owner uses (`voice_tools/connections.rs`).
            let private = crate::bridge_state::private_dir().unwrap_or_else(|| home.dir.clone());
            let options = ConnectionsOptions::production(&config.connections);
            let save = Arc::new(crate::bridge_state::connection);
            ConnectionDesk::new(config.clone(), options, private, save, board).with_trace(trace.clone())
        });
        Self { desk, secrets, trace }
    }

    /// Wait for the next step. Cancellation safe.
    pub(super) async fn next(&mut self) -> Step {
        let desk = async {
            match &mut self.desk {
                Some(desk) => desk.due().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            Ok(()) = self.secrets.changed() => Step::Secrets,
            due = desk => Step::Desk(due),
        }
    }

    /// Codex reads a secret from the environment of a new image, so a changed
    /// one asks for the settled restart, when this bridge can.
    pub(super) async fn follow(&mut self, step: Step, restart: Option<&Restart>) {
        match (step, restart) {
            (Step::Desk(due), _) => {
                if let Some(desk) = &mut self.desk {
                    desk.act(due).await;
                }
            }
            (Step::Secrets, Some(restart)) if !restart.pending() => {
                if let Some(trace) = &mut self.trace {
                    let _ = trace.record("settings.reexec_pending", None, serde_json::json!({}));
                }
                restart.request();
            }
            (Step::Secrets, _) => (),
        }
    }

    pub(super) async fn answer(&mut self, request: SettingsRequest) {
        let desk = self.desk.as_mut();
        request
            .connections(async |request| match desk {
                Some(desk) => reply(work(desk, request).await),
                None => SettingsReply::Unavailable,
            })
            .await;
    }
}

async fn work(desk: &mut ConnectionDesk, request: ConnectionsRequest) -> Result<ConnectionsV2, Refusal> {
    match request {
        ConnectionsRequest::Read => Ok(desk.snapshot()),
        ConnectionsRequest::Operate(operation) => desk.operate(operation).await,
        ConnectionsRequest::Key(name, body) => desk.store_key(&name, &body.key.into_inner()).await,
        ConnectionsRequest::App(name, body) => {
            let secret = body.client_secret.into_inner();
            desk.store_app(&name, &body.client_id, &secret).await
        }
    }
}

fn reply(result: Result<ConnectionsV2, Refusal>) -> SettingsReply {
    match result {
        Ok(connections) => SettingsReply::Connections(connections),
        Err(Refusal(message)) => SettingsReply::InvalidV2(SettingsErrorV2 {
            version: SettingsVersionV2,
            message,
        }),
    }
}
