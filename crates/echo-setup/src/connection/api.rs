//! The bridge's Settings V2 connections routes, on the paired screen server
//! behind an adb forward. The bridge owns every rule and every stored secret.
use super::Stop;
use crate::{
    Failure,
    setup::{exchange, paired},
};
use echo_contracts::secret::Secret;
use echo_screen_contract::settings_v2::{ConnectionOperationV2, ConnectionsV2, SettingsVersionV2};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

const PATH: &str = "/settings/v2/connections";
const INVALID: Failure = Failure("connection_reply_invalid");

pub(super) struct Api<'a> {
    pub(super) port: u16,
    pub(super) pairing: &'a Secret<String>,
    pub(super) deadline: Instant,
}

/// The contract's key and app requests, whose secret is read from `Secret`.
#[derive(Serialize)]
struct Key<'a> {
    version: SettingsVersionV2,
    key: &'a str,
}

#[derive(Serialize)]
struct App<'a> {
    version: SettingsVersionV2,
    client_id: &'a str,
    client_secret: &'a str,
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

impl Api<'_> {
    pub(super) async fn read(&self) -> Result<ConnectionsV2, Stop> {
        self.call(Method::GET, PATH, None).await
    }

    pub(super) async fn operate(&self, operation: &ConnectionOperationV2) -> Result<ConnectionsV2, Stop> {
        self.call(Method::POST, PATH, Some(&body(operation)?)).await
    }

    pub(super) async fn key(&self, name: &str, key: &Secret<String>) -> Result<ConnectionsV2, Stop> {
        let body = body(&Key {
            version: SettingsVersionV2,
            key: key.expose(),
        })?;
        self.call(Method::PUT, &format!("{PATH}/{name}/key"), Some(&body)).await
    }

    pub(super) async fn app(
        &self,
        name: &str,
        client_id: &str,
        secret: &Secret<String>,
    ) -> Result<ConnectionsV2, Stop> {
        let body = body(&App {
            version: SettingsVersionV2,
            client_id,
            client_secret: secret.expose(),
        })?;
        self.call(Method::PUT, &format!("{PATH}/{name}/app"), Some(&body)).await
    }

    async fn call(&self, method: Method, path: &str, body: Option<&Secret<String>>) -> Result<ConnectionsV2, Stop> {
        let url = paired(self.port, path, self.pairing)?;
        let (status, answer) =
            exchange(method, url, body, self.deadline, INVALID.0)
                .await
                .map_err(|error| match error {
                    Failure("setup_observation_failed") => Failure("connection_bridge_unreachable"),
                    error => error,
                })?;
        match status {
            StatusCode::OK => serde_json::from_slice(&answer).map_err(|_| INVALID.into()),
            StatusCode::UNPROCESSABLE_ENTITY => {
                let refusal: Refusal = serde_json::from_slice(&answer).map_err(|_| INVALID)?;
                Err(Stop::Refused(refusal.message))
            }
            StatusCode::UNAUTHORIZED => Err(Failure("setup_pairing_invalid").into()),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => Err(Failure("connection_unsupported").into()),
            StatusCode::SERVICE_UNAVAILABLE => Err(Failure("connection_unavailable").into()),
            _ => Err(Failure("connection_request_failed").into()),
        }
    }
}

fn body(value: &impl Serialize) -> crate::Result<Secret<String>> {
    serde_json::to_string(value)
        .map(Secret::new)
        .map_err(|_| Failure("connection_request_failed"))
}
