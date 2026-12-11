//! Endpoint ownership is scoped to the configured Settings generation.
mod commands;
pub(crate) use commands::refusal;
pub(crate) use commands::reminder_owner::bind as bind_reminder_owner;
pub(crate) mod remote_start;
#[path = "pairing/route.rs"]
mod route;
#[path = "pairing/sign_in.rs"]
mod sign_in;
mod snapshot;
#[cfg(test)]
pub(crate) use snapshot::own_tests;
pub(crate) use snapshot::{OwnCamera, stream as camera_stream};
#[path = "screen/commands.rs"]
mod screen;
pub(crate) use screen::ScreenCommands;
#[path = "speaker/control.rs"]
mod speaker;
#[cfg(test)]
mod tests;
mod transport;
pub(crate) mod voice;

use crate::bridge_mcp::Grant;
use echo_config::{BridgeConfig, McpAuth};
use echo_contracts::endpoint::InstallRequest;
use echo_core_api::Backoff;
use echo_mcp_auth::{AuthError, EndpointExchange, EndpointRegistration, EndpointTokenSource, ExchangeError};
use portos_device::{Attempts, auth_reason};
use std::{
    future::{Future, pending},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{sync::watch, time::sleep};
use transport::{REQUEST_TIMEOUT, Transport};

/// Route read-back retries: Port OS discovers the paired route asynchronously.
const DISCOVERY_DELAYS: [u64; 6] = [0, 5, 30, 120, 600, 1800];
/// A failing exchange is sent again after 1 s, doubling to a one-minute cap.
const EXCHANGE_BACKOFF: Backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));

pub(crate) const UNAVAILABLE: &str = "Port OS endpoint connection is unavailable.";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Off,
    Connecting,
    Connected,
    Unavailable,
    Relink,
    ClearFailed,
}

#[derive(Clone, PartialEq, Eq)]
struct Desired {
    name: Option<String>,
    unlink: u64,
}

pub(crate) struct Control {
    desired: watch::Sender<Desired>,
    status: watch::Receiver<Status>,
}

impl Control {
    pub(crate) fn accept(&self, config: &echo_config::PortosEndpoint) {
        let name = config.enabled.then(|| config.device_name.clone());
        self.desired.send_if_modified(|desired| {
            if desired.name == name {
                return false;
            }
            desired.name = name;
            true
        });
    }

    /// Clear the installation. The endpoint stays off until a different
    /// sign-in commits or Settings change it.
    pub(crate) fn unlink(&self) {
        self.desired
            .send_modify(|desired| desired.unlink = desired.unlink.wrapping_add(1));
    }

    pub(crate) fn present(&self, snapshot: &mut echo_screen_contract::settings_v2::SettingsSnapshotV2) {
        snapshot.warnings.retain(|warning| warning != UNAVAILABLE);
        let status = self.status.borrow();
        let warning = match &*status {
            Status::Off => return,
            Status::Connecting => "Connecting this Echo to Port OS.",
            Status::Connected => "This Echo is connected to Port OS.",
            Status::Unavailable => UNAVAILABLE,
            Status::Relink => "Link this Echo with its own Port OS client to connect the endpoint.",
            Status::ClearFailed => "Port OS endpoint data could not be cleared.",
        };
        snapshot.warnings.push(warning.into());
    }
}

pub(crate) struct Runtime {
    home: PathBuf,
    api_base: String,
    exchange: EndpointExchange,
    transport: Transport,
    desired: watch::Receiver<Desired>,
    status: watch::Sender<Status>,
    bound: sign_in::Bound,
    /// The paired endpoint id, while this Echo is paired.
    own: watch::Sender<Option<String>>,
}

impl Runtime {
    /// The agent's view of this endpoint's camera. Take it after `bind_camera`.
    pub(crate) fn own_camera(&self) -> OwnCamera {
        OwnCamera::new(self.transport.camera.clone(), self.own.subscribe())
    }

    #[cfg(target_os = "android")]
    pub(crate) fn bind_camera(&mut self, exchange: echo_screen_server::Camera, id: String) {
        self.transport.camera.source = Some(Arc::new(snapshot::NativeCamera::new(exchange, id)));
    }

    /// Answer the screen's generative-ui and expression commands with these owners.
    pub(crate) fn bind_screen(&mut self, screen: ScreenCommands) {
        self.transport.screen = screen;
    }

    /// The endpoint runtime for this configuration, or the fixed reason it has none.
    /// Its REST client and gateway trust the bundle the Port OS grant trusts.
    pub(crate) fn configured(config: &BridgeConfig) -> Result<(Self, Control), &'static str> {
        let api = endpoint_api(config).ok_or("no_endpoint_api")?;
        let gateway = config.portos_endpoint.gateway_for(&api).ok_or("no_gateway")?;
        let ca_pem = crate::bridge_mcp::Settings::ca_pem(config).map_err(|_| "ca_unavailable")?;
        let exchange =
            EndpointExchange::open(&api, REQUEST_TIMEOUT, ca_pem.as_deref()).map_err(|_| "endpoint_api_refused")?;
        let transport = Transport::new(&gateway, &api, false, ca_pem.as_deref()).ok_or("gateway_refused")?;
        let home = config.mcp.state_dir.clone().ok_or("no_state_dir")?;
        Ok(Self::new(home, api, exchange, transport, &config.portos_endpoint))
    }

    fn new(
        home: PathBuf,
        api_base: String,
        exchange: EndpointExchange,
        transport: Transport,
        initial: &echo_config::PortosEndpoint,
    ) -> (Self, Control) {
        let (desired_send, desired) = watch::channel(Desired { name: None, unlink: 0 });
        let (status, status_view) = watch::channel(if initial.enabled {
            Status::Connecting
        } else {
            Status::Off
        });
        let control = Control {
            desired: desired_send,
            status: status_view,
        };
        control.accept(initial);
        (
            Self {
                home,
                api_base,
                exchange,
                transport,
                desired,
                status,
                bound: sign_in::Bound::default(),
                own: watch::channel(None).0,
            },
            control,
        )
    }

    pub(crate) async fn scope<T>(
        mut self,
        work: impl Future<Output = T>,
        current_grant: impl Fn() -> Option<Arc<Grant>>,
        trace: Option<crate::bridge_trace::Trace>,
    ) -> T {
        let status = observe(self.status.subscribe(), trace.clone());
        let camera = snapshot::observe(self.transport.camera.source.clone(), trace.clone());
        let observed = async { tokio::join!(status, camera).0 };
        self.transport.trace = trace;
        // Both task-local scopes hold the supervised future by value. Box the
        // Settings generation before wrapping it so they only carry a pointer to it.
        let work = Box::pin(work);
        let supervised = commands::reminder_owner::scope(
            voice::CURRENT.scope(voice::Voice::default(), self.supervise(work, current_grant)),
        );
        tokio::pin!(supervised);
        tokio::select! {
            biased;
            result = &mut supervised => result,
            () = observed => supervised.await,
        }
    }

    /// Pair for the desired name until it changes, an unlink clears the
    /// installation, or a different Port OS sign-in commits.
    async fn supervise<T>(self, work: impl Future<Output = T>, current_grant: impl Fn() -> Option<Arc<Grant>>) -> T {
        let mut unlinked = 0;
        let mut store = None;
        let (mut parking, mut signed_in) = (sign_in::Parking::default(), false);
        let mut changes = self.desired.clone();
        tokio::pin!(work);
        loop {
            let desired = changes.borrow_and_update().clone();
            let mut retired = None;
            if desired.unlink != unlinked {
                retired = Some(self.bound.retired());
                self.clear(&mut store).await;
                unlinked = desired.unlink;
            }
            let name = parking.admit(desired.name.as_deref(), retired, std::mem::take(&mut signed_in));
            self.bound.set(parking.since());
            let active = self.activate(name.as_deref(), &mut store, &current_grant);
            let result = tokio::select! {
                biased;
                result = &mut work => Some(result),
                _ = changes.changed() => None,
                () = active => None,
                () = self.bound.changed(&current_grant) => {
                    note(self.transport.trace.as_ref(), "endpoint.sign_in_changed", serde_json::json!({}));
                    signed_in = true;
                    None
                }
            };
            if let Some(result) = result {
                let unlink = changes.borrow().unlink;
                if unlink != unlinked {
                    self.clear(&mut store).await;
                }
                return result;
            }
            if changes.has_changed().is_err() {
                return work.await;
            }
        }
    }

    async fn clear(&self, store: &mut Option<Arc<EndpointRegistration>>) {
        self.own.send_replace(None);
        let status = match self.store(store) {
            Ok(store) if store.unlink().await.is_ok() => Status::Off,
            _ => Status::ClearFailed,
        };
        self.status.send_replace(status);
    }

    fn store(&self, slot: &mut Option<Arc<EndpointRegistration>>) -> Result<Arc<EndpointRegistration>, AuthError> {
        if let Some(store) = slot {
            return Ok(store.clone());
        }
        let store = Arc::new(EndpointRegistration::open(&self.home)?);
        *slot = Some(store.clone());
        Ok(store)
    }

    async fn activate(
        &self,
        name: Option<&str>,
        store: &mut Option<Arc<EndpointRegistration>>,
        current_grant: &impl Fn() -> Option<Arc<Grant>>,
    ) {
        if let Some(name) = name {
            self.status.send_replace(Status::Connecting);
            let paired = match self.store(store) {
                Ok(store) => self.pair(name, &store, current_grant).await,
                Err(error) => Err(error),
            };
            let status = paired.unwrap_or_else(|error| {
                let failed = serde_json::json!({ "reason": auth_reason(&error) });
                note(self.transport.trace.as_ref(), "endpoint.pair_failed", failed);
                auth_status(&error)
            });
            self.status.send_replace(status);
        } else {
            self.own.send_replace(None);
            self.status.send_if_modified(|status| {
                if matches!(status, Status::Off | Status::ClearFailed) {
                    return false;
                }
                *status = Status::Off;
                true
            });
        }
        pending::<()>().await;
    }

    async fn pair(
        &self,
        name: &str,
        store: &Arc<EndpointRegistration>,
        current_grant: &impl Fn() -> Option<Arc<Grant>>,
    ) -> Result<Status, AuthError> {
        let trace = self.transport.trace.as_ref();
        let owner = sign_in::linked_owner(current_grant, &self.api_base, &self.status, trace).await;
        let pairing = owner.pairing().await.ok_or(AuthError::RelinkRequired)?;
        self.bound.set(sign_in::Since::SignIn(Some(pairing.clone())));
        let record = route::RouteRecord::open(&self.home)?;
        self.own.send_replace(None);
        if let Some(status) = route::migrate(&record, store, &pairing, trace).await? {
            return Ok(status);
        }
        let tokens = owner.endpoint_grant(&self.api_base)?;
        if let Some(status) = self.exchange_pending(name, &pairing, store, &owner, &tokens).await? {
            return Ok(status);
        }
        let install = store.installation().await.ok_or(AuthError::Storage)?;
        self.own.send_replace(install.endpoint_id.clone());
        // Only a refresh after pairing mints tokens with the auth-link claim.
        tokens.refresh_installation().await?;
        let device_id = store.device_id().await;
        let declared = transport::Declared {
            auth_link: &install.auth_link_id,
            device_name: &install.device_name,
            record: &record,
        };
        let serve = self
            .transport
            .serve(&install.auth_link_id, &device_id, &declared, &tokens, &self.status);
        tokio::pin!(serve);
        if install.endpoint_id.is_none() {
            tokio::select! {
                status = &mut serve => return Ok(status),
                () = self.discover(store, &install.auth_link_id, &device_id, &tokens) => {}
            }
        }
        Ok(serve.await)
    }

    /// Send the committed exchange for this name and sign-in until Port OS
    /// answers it. An unanswered request or a server error is sent again
    /// unchanged, with backoff, while Settings shows the endpoint unavailable.
    /// `Some` ends pairing with that status.
    async fn exchange_pending(
        &self,
        name: &str,
        pairing: &str,
        store: &EndpointRegistration,
        owner: &Grant,
        tokens: &dyn EndpointTokenSource,
    ) -> Result<Option<Status>, AuthError> {
        let trace = self.transport.trace.as_ref();
        let mut failures = Attempts::default();
        let mut backoff = EXCHANGE_BACKOFF;
        // A pending request may refer to the previous name. An accepted rename
        // follows that checkpoint rather than altering the old key's body.
        while let Some(exchange) = store.exchange(name, pairing).await? {
            let rename = exchange.auth_link_id().is_some();
            if failures.count == 0 {
                note(trace, "endpoint.exchanging", serde_json::json!({ "rename": rename }));
            }
            let request = InstallRequest::new(exchange.device_id(), exchange.device_name(), exchange.auth_link_id());
            let error = match self.exchange.submit(tokens, exchange.key(), request.shared()).await {
                Ok(result) => {
                    store.complete_exchange(exchange, result.auth_link_id).await?;
                    sign_in::exchanged(trace, failures.count.saturating_add(1), rename);
                    continue;
                }
                Err(error) => error,
            };
            let retry = error.retryable();
            if let Some(attempt) = failures.failed(error.reason()) {
                let failed = serde_json::json!({
                    "reason": error.reason(), "http_class": error.http_status().map(http_class),
                    "http_status": error.http_status(), "attempt": attempt, "retry": retry,
                });
                note(trace, "endpoint.exchange_failed", failed);
            }
            if !retry {
                let relink = error == ExchangeError::Grant && owner.health_status() == "unlinked";
                return Ok(Some(if relink { Status::Relink } else { Status::Unavailable }));
            }
            self.status.send_replace(Status::Unavailable);
            sleep(backoff.next_delay()).await;
        }
        self.status.send_replace(Status::Connecting);
        Ok(None)
    }

    /// Read the paired route back for display and logs. Commands and reports
    /// address the `deviceId`, so the bridge serves while discovery lags; a
    /// found route makes the gateway report its full state again.
    async fn discover(
        &self,
        store: &EndpointRegistration,
        link: &str,
        device_id: &str,
        tokens: &dyn EndpointTokenSource,
    ) {
        let mut result = "unknown";
        for (attempt, delay) in (1_u32..).zip(DISCOVERY_DELAYS) {
            sleep(Duration::from_secs(delay)).await;
            let mut scan = echo_mcp_auth::RouteScan::default();
            let read = self.exchange.read_routes(tokens, device_id, link, &mut scan).await;
            let (outcome, error) = match &read {
                Ok(found) => (if found.is_some() { "found" } else { "none" }, None),
                Err(error) => ("error", Some(*error)),
            };
            let fields = serde_json::json!({"attempt": attempt, "outcome": outcome,
                "reason": error.map(ExchangeError::reason), "http_status": error.and_then(ExchangeError::http_status),
                "pages": scan.pages, "results": scan.results, "routed": scan.routed, "restarts": scan.restarts});
            note(self.transport.trace.as_ref(), "endpoint.route_attempt", fields);
            match read {
                Ok(Some(endpoint_id)) => {
                    self.transport.route_found();
                    self.own.send_replace(Some(endpoint_id.clone()));
                    let stored = store.remember_endpoint(link, endpoint_id).await.is_ok();
                    result = if stored { "found" } else { "unsaved" };
                    break;
                }
                Ok(None) => {}
                Err(error) if error.retryable() => {}
                Err(_) => break,
            }
        }
        let fields = serde_json::json!({ "result": result });
        note(self.transport.trace.as_ref(), "endpoint.route", fields);
    }
}

/// Record one endpoint lifecycle event. Fields carry fixed reasons, counts and
/// HTTP statuses only: never ids, names, tokens or URLs.
fn note(trace: Option<&crate::bridge_trace::Trace>, event: &'static str, fields: serde_json::Value) {
    if let Some(trace) = trace {
        let _ = trace.clone().record(event, None, fields);
    }
}

/// Trace every change of the status Settings presents, from its first change.
async fn observe(mut status: watch::Receiver<Status>, trace: Option<crate::bridge_trace::Trace>) {
    let mut last = status.borrow_and_update().clone();
    while status.changed().await.is_ok() {
        let now = status.borrow_and_update().clone();
        if now != last {
            let fields = serde_json::json!({ "status": now.name() });
            note(trace.as_ref(), "endpoint.status", fields);
            last = now;
        }
    }
    pending::<()>().await;
}

impl Status {
    fn name(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Unavailable => "unavailable",
            Self::Relink => "relink",
            Self::ClearFailed => "clear_failed",
        }
    }
}

pub(super) fn http_class(status: u16) -> String {
    format!("{}xx", status / 100)
}

fn auth_status(error: &AuthError) -> Status {
    match error {
        AuthError::RelinkRequired => Status::Relink,
        _ => Status::Unavailable,
    }
}

fn endpoint_api(config: &BridgeConfig) -> Option<String> {
    if let Some(api) = &config.portos_endpoint.api_base {
        return Some(api.clone());
    }
    // This is the same first server that supplies the configured Port OS grant.
    let server = config
        .mcp
        .server
        .first()
        .filter(|server| server.auth == McpAuth::PortosDeviceCode)?;
    let resource = reqwest::Url::parse(&server.url).ok()?;
    (resource.scheme() == "https").then(|| resource.origin().ascii_serialization())
}

#[cfg(test)]
mod exchange_schedule {
    /// A failing exchange waits 1 s, doubling to a one-minute cap for as long
    /// as it fails: the schedule `Attempts::backoff` gave before A7.
    #[test]
    fn exchange_retry_waits_one_second_doubling_to_a_minute() {
        let mut failures = super::Attempts::default();
        let mut backoff = super::EXCHANGE_BACKOFF;
        let delays: Vec<_> = (0..200)
            .map(|_| {
                failures.failed("server_error");
                let delay = backoff.next_delay();
                assert_eq!(delay, failures.backoff());
                delay.as_secs()
            })
            .collect();
        assert_eq!(delays[..8], [1, 2, 4, 8, 16, 32, 60, 60]);
        assert!(delays[8..].iter().all(|&delay| delay == 60));
    }
}
