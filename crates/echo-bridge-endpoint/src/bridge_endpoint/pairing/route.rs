//! The route record beside the pairing record (`portos-endpoint/route.json`):
//! the plugin the installation is paired for, the sign-in a migration retired,
//! and the hash of the last route declaration Port OS accepted.
//!
//! An installation without it was paired for the retired echo-show plugin.
//! Migration backs that pairing record up (`registration.echo-show.json`,
//! never deleted here), clears the installation while keeping the `deviceId`,
//! and waits for a fresh sign-in the owner approves; that sign-in pairs the
//! Echo for the Port OS Device plugin. Rollback restores the backup with the
//! previous bundle.
use super::{DISCOVERY_DELAYS, Status, note};
use echo_contracts::endpoint::ECHO_PLUGIN_ID;
use echo_mcp_auth::{
    AuthError, CredentialStore as _, EndpointRegistration, EndpointTokenSource, ExchangeError, FileStore,
};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::time::sleep;

const RECORD: &str = "route.json";
const PAIRING: &str = "registration.json";
/// The echo-show pairing record a migration set aside.
pub(super) const BACKUP: &str = "registration.echo-show.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Record {
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_id: Option<String>,
    /// The sign-in the echo-show installation was paired under; it may not pair again.
    #[serde(skip_serializing_if = "Option::is_none")]
    retired_sign_in: Option<String>,
    /// The fingerprint of the last declaration Port OS accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    declared: Option<String>,
}

pub(super) struct RouteRecord {
    store: FileStore,
    record: Mutex<Record>,
}

impl RouteRecord {
    pub(super) fn open(home: &Path) -> Result<Self, AuthError> {
        let store = FileStore::open(&home.join("portos-endpoint"))?;
        let record = match store.load(RECORD)? {
            Some(bytes) => serde_json::from_slice(bytes.expose()).map_err(|_| AuthError::Storage)?,
            None => Record::default(),
        };
        Ok(Self {
            store,
            record: Mutex::new(record),
        })
    }

    /// The fingerprint of the last declaration Port OS accepted.
    pub(super) fn declared(&self) -> Option<String> {
        self.get().declared
    }

    pub(super) fn accept(&self, fingerprint: String) -> Result<(), AuthError> {
        self.update(|record| record.declared = Some(fingerprint))
    }

    fn get(&self) -> Record {
        self.record.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Change the record durably; a failed write changes nothing.
    fn update(&self, change: impl FnOnce(&mut Record)) -> Result<(), AuthError> {
        let mut record = self.record.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = record.clone();
        change(&mut next);
        if next != *record {
            let bytes = serde_json::to_vec(&next).map_err(|_| AuthError::Storage)?;
            self.store.save(RECORD, &bytes)?;
            *record = next;
        }
        Ok(())
    }

    /// Back the pairing record up once (an earlier backup is kept) and
    /// remember the sign-in it was paired under.
    fn retire(&self, sign_in: &str) -> Result<(), AuthError> {
        if self.store.load(BACKUP)?.is_none() {
            let pairing = self.store.load(PAIRING)?.ok_or(AuthError::Storage)?;
            self.store.save(BACKUP, pairing.expose())?;
        }
        self.update(|record| record.retired_sign_in = Some(sign_in.into()))
    }
}

/// Pair for the Port OS Device plugin from here on. An echo-show
/// installation is set aside first, and its sign-in waits (`Relink`) for a
/// fresh one; `Some` ends pairing with that status. Runs before any exchange,
/// so every exchange is the new plugin's.
pub(super) async fn migrate(
    route: &RouteRecord,
    store: &EndpointRegistration,
    sign_in: &str,
    trace: Option<&crate::bridge_trace::Trace>,
) -> Result<Option<Status>, AuthError> {
    if route.get().plugin_id.as_deref() != Some(ECHO_PLUGIN_ID) {
        if store.installation().await.is_some() {
            route.retire(sign_in)?;
            note(trace, "endpoint.migrating", serde_json::json!({}));
        }
        // Clears an echo-show installation or pending exchange; keeps the deviceId.
        store.unlink().await?;
    }
    if route.get().retired_sign_in.as_deref() == Some(sign_in) {
        note(trace, "endpoint.sign_in_required", serde_json::json!({}));
        return Ok(Some(Status::Relink));
    }
    route.update(|record| {
        record.plugin_id = Some(ECHO_PLUGIN_ID.into());
        record.retired_sign_in = None;
    })?;
    Ok(None)
}

impl super::Runtime {
    /// Read the paired route back for display and logs. Commands and reports
    /// address the `deviceId`, so the bridge serves while discovery lags; a
    /// found route makes the gateway report its full state again.
    pub(super) async fn discover(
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

#[cfg(test)]
mod tests {
    use super::*;

    fn read(home: &Path, name: &str) -> Option<Vec<u8>> {
        std::fs::read(home.join("portos-endpoint").join(name)).ok()
    }

    /// An installation paired under `sign_in`, recorded as an echo-show one was.
    async fn installed(home: &Path, sign_in: &str) -> EndpointRegistration {
        let store = EndpointRegistration::open(home).unwrap();
        let exchange = store.exchange("Hall Echo", sign_in).await.unwrap().unwrap();
        store
            .complete_exchange(exchange, "synthetic-link".into())
            .await
            .unwrap();
        store
    }

    #[tokio::test]
    async fn an_echo_show_installation_is_backed_up_and_waits_for_a_fresh_sign_in() {
        let home = tempfile::tempdir().unwrap();
        let store = installed(home.path(), "sign-in-a").await;
        let device_id = store.device_id().await;
        let before = read(home.path(), PAIRING).unwrap();
        let route = RouteRecord::open(home.path()).unwrap();
        let waits = migrate(&route, &store, "sign-in-a", None).await.unwrap();
        assert_eq!(waits, Some(Status::Relink));
        assert!(store.installation().await.is_none());
        assert_eq!(store.device_id().await, device_id, "the deviceId is kept");
        assert_eq!(read(home.path(), BACKUP).unwrap(), before, "backed up, not deleted");

        let reopened = RouteRecord::open(home.path()).unwrap();
        let again = migrate(&reopened, &store, "sign-in-a", None).await.unwrap();
        assert_eq!(again, Some(Status::Relink), "the retired sign-in never pairs again");
        assert_eq!(migrate(&reopened, &store, "sign-in-b", None).await.unwrap(), None);
        let record: serde_json::Value = serde_json::from_slice(&read(home.path(), RECORD).unwrap()).unwrap();
        assert_eq!(record, serde_json::json!({ "pluginId": ECHO_PLUGIN_ID }));
        assert_eq!(
            read(home.path(), BACKUP).unwrap(),
            before,
            "the backup outlives the migration"
        );
    }

    #[tokio::test]
    async fn a_port_os_device_installation_and_a_fresh_echo_pair_at_once() {
        let fresh = tempfile::tempdir().unwrap();
        let store = EndpointRegistration::open(fresh.path()).unwrap();
        let route = RouteRecord::open(fresh.path()).unwrap();
        assert_eq!(migrate(&route, &store, "sign-in-a", None).await.unwrap(), None);
        assert!(read(fresh.path(), BACKUP).is_none());

        let exchange = store.exchange("Hall Echo", "sign-in-a").await.unwrap().unwrap();
        store
            .complete_exchange(exchange, "synthetic-link".into())
            .await
            .unwrap();
        assert_eq!(migrate(&route, &store, "sign-in-a", None).await.unwrap(), None);
        assert!(store.installation().await.is_some(), "this plugin's installation stays");
    }

    #[test]
    fn the_accepted_declaration_survives_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let route = RouteRecord::open(home.path()).unwrap();
        assert_eq!(route.declared(), None);
        route.accept("synthetic-fingerprint".into()).unwrap();
        let reopened = RouteRecord::open(home.path()).unwrap();
        assert_eq!(reopened.declared().as_deref(), Some("synthetic-fingerprint"));
    }
}
