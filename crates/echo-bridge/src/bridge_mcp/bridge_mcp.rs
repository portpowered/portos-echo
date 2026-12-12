//! One runtime grant owner; operator processes never open the durable store.
pub mod bridge_clock;
#[cfg(test)]
pub(crate) mod bridge_component;
mod bridge_control;
mod bridge_events;
mod bridge_http;
pub(crate) mod bridge_operations;
pub(crate) use echo_bridge_world::bridge_presentation;
mod bridge_settings;
mod bridge_token;

use crate::Error;
use crate::bridge_settings::openai_account::Account;
use crate::bridge_world::GrantPort;
pub use bridge_control::{Command, Prepared, parse};
use bridge_presentation::Presentation;
pub use bridge_settings::Settings;
pub(crate) use bridge_token::Token;
use echo_core_api::{GrantFailure, PortosCommand, PortosEvent};
use echo_mcp_auth::{AuthClient, AuthError, GrantStatus};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};
use tokio::{sync::mpsc, task::JoinHandle};

/// The grant service. Its access fence (blocked, scope generation and denials,
/// failure latches) lives in World behind `port`.
pub(crate) struct Grant {
    client: AuthClient,
    port: GrantPort,
    presentation: Presentation,
    epoch: u64,
    started: tokio::time::Instant,
    trace: Mutex<crate::bridge_trace::Trace>,
    operation: AtomicU64,
    reloaded: AtomicBool,
    operator: bridge_operations::Operator,
    screen_operation: Mutex<bridge_operations::ScreenOperation>,
}

impl Grant {
    pub(crate) fn save_at_ready(&self) {
        self.client.save_grant_at_ready();
    }

    pub(crate) fn endpoint_grant(&self, api_base: &str) -> Result<echo_mcp_auth::EndpointGrant<'_>, AuthError> {
        self.client.endpoint_grant(api_base)
    }

    /// Why this grant's sign-in does not cover the endpoint audience and
    /// scopes, as a fixed reason; `None` when it does.
    pub(crate) async fn endpoint_unready(&self, api_base: &str) -> Option<&'static str> {
        self.client.endpoint_unready(api_base).await
    }

    /// The sign-in the committed grant came from, linked or still being
    /// replaced; `None` without a grant. A new sign-in always changes it.
    pub(crate) async fn pairing(&self) -> Option<String> {
        self.client.pairing().await
    }

    fn now(&self) -> u64 {
        self.epoch.saturating_add(self.started.elapsed().as_secs())
    }
    fn reject(&self, message: &str) {
        self.block();
        if self.presentation.rejected(message).is_err() {
            self.port.send(|grant| PortosEvent::Failed {
                grant,
                part: GrantFailure::Screen,
            });
        }
    }

    fn block(&self) {
        self.port.send(|grant| PortosEvent::Block { grant });
        self.presentation.grant_changed.notify_one();
    }

    /// The committed grant owns access again. A new link starts the next
    /// scope generation; one that cannot start keeps the grant blocked.
    fn admit(&self, new_link: bool) -> Result<(), AuthError> {
        self.port.send(|grant| PortosEvent::Admit { grant, new_link });
        self.presentation.grant_changed.notify_one();
        if self.blocked() {
            Err(AuthError::Storage)
        } else {
            Ok(())
        }
    }

    pub fn link_status(&self) -> echo_screen_contract::settings_v1::LinkStatusV1 {
        use echo_screen_contract::settings_v1::LinkStatusV1;
        if !self.blocked() && self.client.has_grant() {
            LinkStatusV1::Linked
        } else {
            LinkStatusV1::LinkRequired
        }
    }

    /// Project only the usable grant scopes from the existing owner.
    pub(crate) async fn granted_scopes(&self) -> Option<Vec<String>> {
        if self.blocked() {
            return None;
        }
        self.grant_status().await.scopes
    }

    /// Read the usable committed grant for Settings without exposing its identity.
    pub(crate) async fn grant_status(&self) -> GrantStatus {
        let mut status = self.client.grant_status().await;
        // Linking blocks access while the previous grant is still committed.
        if self.blocked() {
            status.scopes = None;
        }
        status
    }

    pub fn blocked(&self) -> bool {
        self.port.view().blocked
    }

    pub fn scope_generation(&self) -> u64 {
        self.port.view().scope_generation
    }

    /// Record a tool scope Port OS denied, once per tool and scope in the
    /// generation the call started in, while the grant is not blocked.
    pub fn scope_denied(&self, generation: u64, tool: &str, scope: &'static str) -> Result<(), Error> {
        let command = self.port.send(|grant| PortosEvent::ScopeDenied {
            grant,
            generation,
            tool,
            scope,
        });
        if command == Some(PortosCommand::RecordScopeDenial) {
            self.event(
                "mcp.scope_insufficient",
                serde_json::json!({"tool":tool,"missing_scope":scope}),
            )
            .map_err(Error::Mcp)?;
        }
        Ok(())
    }

    pub fn health_status(&self) -> &'static str {
        let view = self.port.view();
        if view.blocked || !self.client.has_grant() {
            "unlinked"
        } else if view.denials > 0 {
            "relink_for_scope"
        } else {
            "linked"
        }
    }

    pub fn check(&self) -> Result<(), Error> {
        let view = self.port.view();
        if view.trace_failed {
            Err(Error::Trace)
        } else if view.screen_failed {
            Err(Error::Screen)
        } else {
            Ok(())
        }
    }
}

pub(crate) struct Runtime {
    pub grant: Arc<Grant>,
    pub address: SocketAddr,
    pub operator: bridge_operations::Operator,
    tasks: Vec<JoinHandle<()>>,
}

impl Runtime {
    #[cfg(test)]
    pub async fn open(
        settings: Settings,
        presentation: Presentation,
        trace: crate::bridge_trace::Trace,
        epoch: Option<u64>,
    ) -> Result<Self, Error> {
        Self::open_with_account(settings, presentation, trace, epoch, None).await
    }

    pub async fn open_with_account(
        settings: Settings,
        presentation: Presentation,
        trace: crate::bridge_trace::Trace,
        epoch: Option<u64>,
        account: Option<Account>,
    ) -> Result<Self, Error> {
        let mut trace = trace;
        let client = open_client(&settings, epoch, &mut trace).await?;
        let port = GrantPort::open(trace.world()).ok_or(Error::Control)?;
        let token = bridge_control::pairing(&settings.pairing_file)?;
        let listener = tokio::net::TcpListener::bind(settings.listen)
            .await
            .map_err(|_| Error::Control)?;
        let address = listener.local_addr().map_err(|_| Error::Control)?;
        let (send, receive) = mpsc::channel(1);
        let operator = bridge_operations::Operator::new(send);
        let grant = Arc::new(Grant {
            client,
            port,
            presentation,
            epoch: match epoch {
                Some(epoch) => epoch,
                None => echo_core_api::Clock::now(&echo_core_api::SystemClock)
                    .wall
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|_| Error::Control)?
                    .as_secs(),
            },
            started: tokio::time::Instant::now(),
            trace: Mutex::new(trace),
            operation: AtomicU64::new(0),
            reloaded: AtomicBool::new(true),
            operator: operator.clone(),
            screen_operation: Mutex::default(),
        });
        let mut runtime = Self {
            grant,
            address,
            operator,
            tasks: Vec::new(),
        };
        runtime.tasks = vec![
            tokio::spawn(bridge_operations::serve(runtime.grant.clone(), receive)),
            tokio::spawn(bridge_http::serve(listener, token, runtime.operator.clone(), account)),
        ];
        Ok(runtime)
    }

    pub async fn close(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        for task in &mut self.tasks {
            let _ = task.await;
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Unseal an eligible backup once and force issuer confirmation before exposing it.
async fn open_client(
    settings: &Settings,
    epoch: Option<u64>,
    trace: &mut crate::bridge_trace::Trace,
) -> Result<AuthClient, Error> {
    use crate::bridge_state::portos::{Backup, Boot};
    let options = settings.auth_options();
    let Some(backup) = Backup::new(&options, trace) else {
        return AuthClient::open_configured(options, epoch, settings.ca_pem.as_deref())
            .await
            .map_err(Error::Mcp);
    };
    let (boot, generation) = backup.prepare().map_err(|_| Error::Mcp(AuthError::Storage))?;
    let opened = AuthClient::open_configured(options, epoch, settings.ca_pem.as_deref()).await;
    if boot == Boot::Confirm && opened.is_err() {
        record_restore(trace, false);
    }
    let client = opened.map_err(Error::Mcp)?.with_grant_backup(backup, generation);
    match boot {
        Boot::Confirm => {
            let admitted = client.force_refresh().await.is_ok();
            if !admitted {
                client.discard_restored_grant().await.map_err(Error::Mcp)?;
            }
            record_restore(trace, admitted);
        }
        Boot::Discard => client.discard_restored_grant().await.map_err(Error::Mcp)?,
        Boot::Ordinary => (),
    }
    Ok(client)
}

fn record_restore(trace: &mut crate::bridge_trace::Trace, admitted: bool) {
    let item = crate::bridge_state::Item::PortosGrant.name();
    let (event, fields) = if admitted {
        ("state.restored", serde_json::json!({"item": item}))
    } else {
        (
            "state.restore_failed",
            serde_json::json!({"item": item, "reason": "not_admitted"}),
        )
    };
    let _ = trace.record(event, None, fields);
}

pub(crate) fn category(error: &AuthError) -> &'static str {
    match error {
        AuthError::Discovery => "discovery",
        AuthError::RegistrationUnavailable => "registration_unavailable",
        AuthError::RegistrationRefused => "registration_refused",
        AuthError::Transport => "transport",
        AuthError::Protocol => "protocol",
        AuthError::AccessDenied => "access_denied",
        AuthError::Expired => "expired",
        AuthError::RelinkRequired => "relink_required",
        AuthError::Storage => "storage",
    }
}
