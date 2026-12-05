//! T3: Settings service, registered grants, REST/uplink and gateway over loopback,
//! against the strict live Port OS fake in `echo_mcp_auth::mock`.
use super::*;
use crate::{
    bridge_mcp,
    bridge_settings::{SettingsHost, SettingsService},
    bridge_trace::Trace,
};
use echo_config::{AgentTools, HomeConfig, McpAuth, McpServer, SettingsOverlay};
use echo_contracts::secret::Secret;
use echo_mcp_auth::{AuthOptions, LinkClient, mock::Mock};
use echo_screen_contract::settings_v1::PromptTextsV1;
use gateway_test_peer::Gateway;
use serde_json::{Value, json};
use std::{fs, path::Path};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, advance},
};

#[path = "command_tests.rs"]
mod command_tests;
#[path = "gateway_test_peer.rs"]
mod gateway_test_peer;
#[path = "pairing/relink_witness.rs"]
mod relink_tests;
#[path = "setup_tests.rs"]
mod setup_tests;
#[path = "snapshot/witness.rs"]
mod snapshot_tests;
#[path = "speaker/ack_witness.rs"]
mod speaker_ack_tests;
#[path = "speaker/witness.rs"]
mod speaker_tests;
#[path = "voice_tests.rs"]
mod voice_tests;

const SETTINGS_TOKEN: &str = "synthetic-paired-settings";
const LINK: &str = "loopback link/%";
const EPOCH: u64 = 1_800_000_000;
/// The first token minted by a refresh after pairing: it carries the auth-link claim.
const CLAIMED: &str = "endpoint-access-4";
/// The bridge's stable deviceId, seeded before pairing so frames can address it.
const DEVICE: &str = "5e1ec7ed-0000-4000-8000-00000000ec40";

fn scopes() -> Vec<String> {
    echo_contracts::endpoint::ENDPOINT_SCOPES.map(String::from).to_vec()
}

async fn registered(mock: &Mock, home: &Path) -> bridge_mcp::Runtime {
    fs::create_dir_all(home.join("portos-endpoint")).unwrap();
    fs::write(
        home.join("portos-endpoint/registration.json"),
        json!({"version":1,"deviceId":DEVICE}).to_string(),
    )
    .unwrap();
    let register = "/synthetic-registration";
    {
        let mut state = mock.state.lock().unwrap();
        let mut metadata = echo_mcp_auth::mock::metadata(&mock.base);
        metadata["registration_endpoint"] = json!(format!("{}{register}", mock.base));
        state.metadata = Some(metadata);
        state.fault = Some((register.into(), 201, json!({"client_id":"synthetic-dcr"})));
    }
    let owner = grant_owner(mock, home, EPOCH).await;
    let mut operation = owner
        .operator
        .start(bridge_mcp::bridge_operations::Operation::Link)
        .ok()
        .unwrap();
    let instructions = operation.progress.recv().await.unwrap();
    assert!(matches!(instructions, echo_screen_contract::UiState::LinkCode { .. }));
    advance(Duration::from_secs(5)).await;
    assert_eq!(operation.result.await.unwrap().unwrap(), "linked");
    owner
}

async fn grant_owner(mock: &Mock, home: &Path, epoch: u64) -> bridge_mcp::Runtime {
    let pairing = home.join("pair");
    fs::write(&pairing, SETTINGS_TOKEN).unwrap();
    let settings = bridge_mcp::Settings {
        options: AuthOptions {
            resource_url: format!("{}/mcp", mock.base),
            client_id: LinkClient::Automatic {
                name: "Echo Test".into(),
            },
            scopes: scopes(),
            request_timeout: REQUEST_TIMEOUT,
            storage_dir: home.into(),
        },
        ca_pem: None,
        listen: ([127, 0, 0, 1], 0).into(),
        pairing_file: pairing,
    };
    let presentation = bridge_mcp::bridge_presentation::Presentation::new(None);
    let trace = Trace::open(&home.join("trace"), "api_key").unwrap();
    bridge_mcp::Runtime::open(settings, presentation, trace, Some(epoch))
        .await
        .unwrap()
}

struct Settings {
    server: echo_screen_server::ScreenServer,
    actions: String,
    client: reqwest::Client,
    stop: oneshot::Sender<()>,
    owner: JoinHandle<()>,
    _states: mpsc::Sender<echo_screen_contract::UiState>,
}

impl Settings {
    async fn open(home: &Path, mock: &Mock, gateway: &Gateway, grant: Arc<Grant>) -> Self {
        Self::with_base(home, mock, gateway, grant, false).await
    }

    async fn with_base(home: &Path, mock: &Mock, gateway: &Gateway, grant: Arc<Grant>, base_enabled: bool) -> Self {
        let (service, send) = Self::configured(home, mock, gateway, base_enabled);
        Self::serve(service, send, grant).await
    }

    fn configured(
        home: &Path,
        mock: &Mock,
        gateway: &Gateway,
        base_enabled: bool,
    ) -> (SettingsService, mpsc::Sender<echo_screen_server::SettingsRequest>) {
        Self::with_camera(home, mock, gateway, base_enabled, None)
    }

    fn with_camera(
        home: &Path,
        mock: &Mock,
        gateway: &Gateway,
        base_enabled: bool,
        camera: Option<Arc<dyn snapshot::CameraSource>>,
    ) -> (SettingsService, mpsc::Sender<echo_screen_server::SettingsRequest>) {
        let (owner, desired) = settings_owner(home, mock, base_enabled);
        let (service, send) = SettingsService::resume(Box::new(owner));
        let mut transport = Transport::new(&gateway.template, &mock.base, true, None).unwrap();
        transport.camera.source = camera;
        let runtime = Runtime::new(
            home.into(),
            mock.base.clone(),
            EndpointExchange::loopback(&mock.base, REQUEST_TIMEOUT).unwrap(),
            transport,
            &desired,
        );
        (
            service
                .with_endpoint(runtime)
                .with_trace(Trace::open(&home.join("settings-trace"), "api_key").unwrap()),
            send,
        )
    }

    async fn serve(
        service: SettingsService,
        send: mpsc::Sender<echo_screen_server::SettingsRequest>,
        grant: Arc<Grant>,
    ) -> Self {
        Self::serve_with_owner(send, |done| {
            tokio::spawn(async move {
                let work = async {
                    let _ = done.await;
                };
                service
                    .scope_with_grant(work, || grant.link_status(), || Some(grant.clone()))
                    .await;
            })
        })
        .await
    }

    async fn serve_with_owner(
        send: mpsc::Sender<echo_screen_server::SettingsRequest>,
        start: impl FnOnce(oneshot::Receiver<()>) -> JoinHandle<()>,
    ) -> Self {
        let (stop, done) = oneshot::channel();
        let owner = start(done);
        let (states, input) = mpsc::channel(8);
        let server = echo_screen_server::serve_with_settings(
            ([127, 0, 0, 1], 0).into(),
            Secret::new(SETTINGS_TOKEN.into()),
            input,
            Some(send),
        )
        .await
        .unwrap();
        let actions = format!(
            "http://127.0.0.1:{}/settings/v2?token={SETTINGS_TOKEN}", // lint-rules: allow-literal port interpolated from the loopback Settings listener
            server.bound_addr.port()
        );
        Self {
            server,
            actions,
            client: reqwest::Client::new(),
            stop,
            owner,
            _states: states,
        }
    }

    async fn save(&self, enabled: bool, name: &str) {
        let response = self
            .client
            .patch(&self.actions)
            .json(&json!({"version":2,"settings":{"portos":{"endpoint_enabled":enabled,"endpoint_name":name}}}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"version":2,"restart_pending":false})
        );
    }

    async fn snapshot(&self) -> Value {
        let response = self.client.get(&self.actions).send().await.unwrap();
        assert_eq!(response.status(), 200);
        response.json().await.unwrap()
    }

    async fn unlink(&self) {
        let response = self
            .client
            .post(self.actions.replace("/settings/v2?", "/settings/v2/portos?"))
            .json(&json!({"version":2, "operation":"unlink", "confirm":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 202);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"version":2, "operation":"unlink"})
        );
    }

    async fn close(mut self) {
        self.stop.send(()).unwrap();
        self.owner.await.unwrap();
        self.server.shutdown().await.unwrap();
    }
}

fn settings_owner(home: &Path, mock: &Mock, base_enabled: bool) -> (SettingsHost, echo_config::PortosEndpoint) {
    let mut config = BridgeConfig::from_toml_str(include_str!("../../../../examples/bridge.echo.toml")).unwrap();
    config.home = Some(HomeConfig {
        dir: home.join("settings"),
        agent_tools: AgentTools::default(),
    });
    config.mcp.scopes = scopes();
    config.portos_endpoint.api_base = Some(mock.base.replacen("http://", "https://", 1));
    config.portos_endpoint.gateway_url = Some("wss://127.0.0.1:1/devices/{authLinkId}".into());
    if base_enabled {
        config.portos_endpoint.enabled = true;
        config.portos_endpoint.device_name = "Hall Echo".into();
    }
    config.mcp.server = vec![McpServer {
        name: "portos".into(),
        url: format!("{}/mcp", mock.base),
        auth: McpAuth::PortosDeviceCode,
        bearer_file: None,
        allow_tools: vec![],
    }];
    let text = fs::read_to_string(home.join("settings/settings.toml"));
    let overlay = if text
        .as_ref()
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    {
        SettingsOverlay::default()
    } else {
        SettingsOverlay::from_toml_str(&text.unwrap()).unwrap()
    };
    let desired = overlay.apply_to(&config).unwrap().portos_endpoint;
    let owner = SettingsHost::open(
        config,
        overlay,
        PromptTextsV1 {
            voice: echo_config::LIVE_INSTRUCTIONS.into(),
            runner: echo_config::RUNNER_INSTRUCTIONS.into(),
        },
        vec![],
    )
    .unwrap();
    (owner, desired)
}

#[tokio::test(start_paused = true)]
async fn t3_endpoint_pair_settings_to_gateway_and_report() {
    Box::pin(bridge_mcp::bridge_component::drive(async {
        let home = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let mut grant = registered(&mock, home.path()).await;
        let mut gateway = Gateway::open(&mock).await;
        let settings = Settings::open(home.path(), &mock, &gateway, grant.grant.clone()).await;
        let before = settings.snapshot().await;
        assert_eq!(before["portos"]["endpoint_enabled"], false);
        assert_eq!(before["portos"]["link_status"], "linked");
        assert!(gateway.received.try_recv().is_err());
        settings.save(true, "Hall Echo").await;
        gateway.assert_upgrade(CLAIMED).await;
        assert_eq!(settings.snapshot().await["portos"]["challenge"], Value::Null);
        assert_installed(home.path(), &mock).await;
        let settings = restart_and_rename(settings, home.path(), &mock, &mut gateway, &mut grant, started).await;
        setup_tests::assert_rest_audiences(&mock).await;
        let device_id = read_install(home.path())["deviceId"].clone();
        settings.unlink().await;
        gateway.assert_disconnect().await;
        assert_unlinked(home.path(), &settings, device_id).await;
        setup_tests::assert_unclaimed_gateway_token(&mut gateway).await;
        settings.close().await;
        grant.close().await;
    }))
    .await;
}

async fn restart_and_rename(
    settings: Settings,
    home: &Path,
    mock: &Mock,
    gateway: &mut Gateway,
    grant: &mut bridge_mcp::Runtime,
    started: Instant,
) -> Settings {
    disable_and_resume(&settings, gateway).await;
    settings.save(true, "Kitchen").await;
    gateway.assert_disconnect().await;
    gateway.assert_upgrade(CLAIMED).await;
    settings.close().await;
    gateway.assert_disconnect().await;
    grant.close().await;
    // Reopen at the simulated wall time of the still-running issuer.
    *grant = grant_owner(mock, home, EPOCH + started.elapsed().as_secs()).await;

    let reopened = Settings::open(home, mock, gateway, grant.grant.clone()).await;
    gateway.assert_upgrade("endpoint-access-6").await;
    assert_eq!(reopened.snapshot().await["portos"]["endpoint_name"], "Kitchen");
    assert_rename(home, mock);
    reopened
}

async fn disable_and_resume(settings: &Settings, gateway: &mut Gateway) {
    settings.save(false, "Hall Echo").await;
    gateway.assert_disconnect().await;
    advance(Duration::from_secs(61)).await;
    assert!(gateway.received.try_recv().is_err());
    assert_eq!(settings.snapshot().await["portos"]["endpoint_enabled"], false);
    settings.save(true, "Hall Echo").await;
    gateway.assert_upgrade(CLAIMED).await;
}

fn assert_rename(home: &Path, mock: &Mock) {
    let stored = read_install(home);
    let state = mock.state.lock().unwrap();
    let exchanges: Vec<_> = state
        .requests
        .iter()
        .filter(|request| request.path == "/plugin-auth-code-exchanges")
        .collect();
    assert_eq!(exchanges.len(), 2);
    let rename = exchanges[1].json.as_ref().unwrap();
    assert_eq!(rename["authLinkId"], LINK);
    assert_eq!(rename["pluginAuthenticationData"]["deviceId"], stored["deviceId"]);
    assert_eq!(rename["pluginAuthenticationData"]["deviceName"], "Kitchen");
    assert_ne!(
        exchanges[0].headers["idempotency-key"],
        exchanges[1].headers["idempotency-key"]
    );
    assert_eq!(
        state
            .requests
            .iter()
            .filter(|request| request.path == "/custom/link")
            .count(),
        1
    );
}

async fn assert_unlinked(home: &Path, settings: &Settings, device_id: Value) {
    let state = read_install(home);
    assert_eq!(state, json!({"version":1,"deviceId":device_id}));
    for _ in 0..50 {
        if settings.snapshot().await["portos"]["link_status"] == "link_required" {
            return;
        }
    }
    assert_eq!(settings.snapshot().await["portos"]["link_status"], "link_required");
}

fn read_install(home: &Path) -> Value {
    serde_json::from_slice(&fs::read(home.join("portos-endpoint/registration.json")).unwrap()).unwrap()
}

/// The installation is stored, the route read-back found this Echo's endpoint,
/// and the first state report passed the strict report validation.
async fn assert_installed(home: &Path, mock: &Mock) {
    let stored = wait_endpoint(home).await;
    let install = EndpointRegistration::open(home).unwrap().installation().await.unwrap();
    assert_eq!(install.auth_link_id, LINK);
    assert_eq!(install.device_name, "Hall Echo");
    assert_eq!(
        install.endpoint_id.as_deref(),
        Some(echo_mcp_auth::mock::ECHO_ENDPOINT_ID)
    );
    assert_initial_report(mock, &stored["deviceId"]).await;
    assert_install_exchange(mock, &stored);
}

pub(super) async fn wait_endpoint(home: &Path) -> Value {
    loop {
        let stored = read_install(home);
        if !stored["installation"]["endpointId"].is_null() {
            return stored;
        }
        tokio::task::yield_now().await;
    }
}

pub(super) async fn messages(mock: &Mock, count: usize) -> Vec<Value> {
    loop {
        let found: Vec<_> = mock
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| request.path == "/messages")
            .filter_map(|request| request.json.clone())
            .collect();
        if found.len() >= count {
            return found;
        }
        tokio::task::yield_now().await;
    }
}

/// The bridge's report a generic route message carries, in the report's own
/// shape (`requestId`, `sampledAtMs`, `speaker`, `assistant`, `expression`,
/// `sessionEnded` and one reply), so witnesses read one form: the inverse of
/// `wire::message`. A declaration carries none and projects to `{}`.
pub(super) fn projected(body: &Value) -> Value {
    let mut report = serde_json::Map::new();
    if let Some(token) = body["context"]["correlationToken"].as_str() {
        report.insert("requestId".into(), json!(token));
    }
    let payload = &body["payload"];
    let mut sampled = payload["timeOfSample"].as_str();
    let reply = match body["header"]["name"].as_str().unwrap_or_default() {
        "attribute-report" => {
            sampled = attributes(payload, &mut report);
            None
        }
        "session-ended" => Some(("sessionEnded", payload.clone())),
        "error-dispatch" => Some(("error", dispatched(&payload["error"]))),
        "get-snapshot-response" => {
            let image = &payload["image"];
            let snapshot = json!({"width":image["width"],"height":image["height"],"data":image["data"]});
            Some(("snapshot", snapshot))
        }
        "start-session-response" => Some(("startSession", payload.clone())),
        "end-session-response" => Some(("endSession", payload.clone())),
        "get-surface-response" => Some(("surface", payload.clone())),
        "get-components-response" => Some(("components", payload.clone())),
        _ => None,
    };
    if let Some((name, value)) = reply {
        report.insert(name.into(), value);
    }
    if let Some(ms) = sampled.and_then(epoch_ms) {
        report.insert("sampledAtMs".into(), json!(ms));
    }
    Value::Object(report)
}

/// An attribute report's speaker, assistant and expression claims; returns
/// their sample time.
fn attributes<'a>(payload: &'a Value, report: &mut serde_json::Map<String, Value>) -> Option<&'a str> {
    let (mut speaker, mut assistant) = (serde_json::Map::new(), serde_json::Map::new());
    let mut sampled = None;
    let attributes = payload["items"][0]["attributes"].as_array().into_iter().flatten();
    for attribute in attributes {
        let namespace = attribute["namespace"].as_str().unwrap_or_default();
        let interface = namespace
            .strip_prefix(echo_contracts::endpoint::CAPABILITY_PREFIX)
            .unwrap_or_default();
        let value = attribute["value"]["value"].clone();
        sampled = sampled.or_else(|| attribute["sampledAt"].as_str());
        let (claim, name, value) = match (interface, attribute["name"].as_str().unwrap_or_default()) {
            ("speaker", name @ ("volume" | "muted")) => (&mut speaker, name, value),
            ("assistant-session", "state") => (&mut assistant, "state", value),
            ("assistant-session", "session-id") => (&mut assistant, "sessionId", value),
            ("assistant-session", "origin") => (&mut assistant, "origin", value),
            ("facial-expression", "expression") => (&mut *report, "expression", json!({"value":value})),
            _ => continue,
        };
        claim.insert(name.into(), value);
    }
    for (name, claim) in [("speaker", speaker), ("assistant", assistant)] {
        if !claim.is_empty() {
            report.insert(name.into(), Value::Object(claim));
        }
    }
    sampled
}

/// A dispatch error as the bridge refused: its code, and the session id and
/// origin of a `BUSY` or the field pointer its message names.
fn dispatched(error: &Value) -> Value {
    let mut refused = json!({"code":error["code"]});
    let message = error["message"].as_str().unwrap_or_default();
    if let Some(session) = message.strip_prefix("sessionId=") {
        let (id, origin) = session.split_once(" origin=").unwrap_or((session, ""));
        refused["sessionId"] = json!(id);
        refused["origin"] = json!(origin);
    } else if message.starts_with('/') {
        refused["field"] = json!(message);
    }
    refused
}

/// Milliseconds since the epoch of an RFC 3339 UTC time with milliseconds,
/// as `wire::rfc3339` writes it.
fn epoch_ms(stamp: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> { stamp.get(range)?.parse().ok() };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let seconds = (number(11..13)? * 60 + number(14..16)?) * 60 + number(17..19)?;
    // Days from the civil date (proleptic Gregorian), March-based years.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some((days * 86_400 + seconds) * 1000 + number(20..23)?)
}

#[test]
fn a_generic_message_projects_back_to_the_bridge_report() {
    use echo_contracts::endpoint::{AssistantReport, AssistantState, Report, SpeakerReport, wire};
    let report = Report {
        sampled_at_ms: Some(951_825_600_125),
        speaker: Some(SpeakerReport {
            volume: 35,
            muted: true,
        }),
        assistant: Some(AssistantReport::new(AssistantState::Idle, None)),
        request_id: Some("volume".into()),
        ..Report::default()
    };
    let body = serde_json::to_value(wire::message(DEVICE, &report)).unwrap();
    assert_eq!(projected(&body), serde_json::to_value(&report).unwrap());
    let origin = echo_contracts::endpoint::SessionOrigin::Wake;
    let busy = Report::reply("busy", echo_contracts::endpoint::Reply::busy("s-1", origin));
    let body = serde_json::to_value(wire::message(DEVICE, &busy)).unwrap();
    assert_eq!(projected(&body), serde_json::to_value(&busy).unwrap());
}

pub(super) fn assert_no_refusals(mock: &Mock) {
    assert_eq!(mock.state.lock().unwrap().endpoint.refusals, Vec::<String>::new());
}

/// The route is declared first, then its state reported.
async fn assert_initial_report(mock: &Mock, device_id: &Value) {
    let mut sent = messages(mock, 2).await;
    assert_eq!(sent[0]["header"]["name"], "route-discovery-report");
    let report = sent.remove(1);
    let request = mock
        .state
        .lock()
        .unwrap()
        .requests
        .iter()
        .find(|r| r.path == "/messages")
        .cloned()
        .unwrap();
    assert_eq!(request.headers["authorization"], format!("Bearer {CLAIMED}"));
    assert!(!request.headers.contains_key("dpop"));
    let provider = format!("{}control-routes-provider", echo_contracts::endpoint::CAPABILITY_PREFIX);
    assert_eq!(
        report["header"],
        json!({"namespace":provider,"name":"attribute-report","version":"1.0"})
    );
    assert_eq!(report["target"], json!({"type":"ROUTE","value":device_id}));
    let item = &report["payload"]["items"][0];
    assert_eq!(item["associatedPluginRouteId"], *device_id);
    assert_eq!(item["attributes"][0]["value"], json!({"value":"IDLE"}));
    assert!(item["attributes"][0]["sampledAt"].is_string());
    assert!(item.get("unavailableAttributes").is_none());
    assert_no_refusals(mock);
}

fn assert_install_exchange(mock: &Mock, stored: &Value) {
    let state = mock.state.lock().unwrap();
    assert!(state.endpoint.mcp_claimed);
    assert!(state.endpoint.endpoint_claimed);
    let exchange = state
        .requests
        .iter()
        .find(|r| r.path == "/plugin-auth-code-exchanges")
        .unwrap();
    assert_eq!(exchange.headers["authorization"], "Bearer endpoint-access-2");
    assert!(!exchange.headers.contains_key("dpop"));
    assert_eq!(
        exchange.json.as_ref().unwrap(),
        &json!({
            "principalId":"~self","pluginId":echo_contracts::endpoint::ECHO_PLUGIN_ID,
            "pluginAuthenticationData":{"deviceId":stored["deviceId"],"deviceName":"Hall Echo","model":"Echo Show"}
        })
    );
    let routes = state.requests.iter().find(|r| r.path == "/routes").unwrap();
    assert_eq!(routes.query["owner"], "~caller");
}
