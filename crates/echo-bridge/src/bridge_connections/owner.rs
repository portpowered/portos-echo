//! The connections owner: one per call, beside the call's tool session. It
//! keeps the saved list in the home overlay, renders it into the app server's
//! config and holds at most one sign-in waiting for the phone (`login.rs`) or
//! for the user to link a `ChatGPT` connector (`chatgpt.rs`).
//! Tool text and traces carry names and states only, never a URL or `state`.
use super::{
    callback_front::CallbackFront,
    credentials,
    tools::{ConnectionRequest, ConnectionSource, ConnectionTool, refused, said},
};
use crate::{Error, bridge_codex::config_edits, bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_agent_api::ToolResult;
use echo_config::{ApprovalMode, BridgeConfig, Connection, SettingsConnection, SettingsOverlay, connection_catalog};
use echo_contracts::secret::Secret;
use echo_screen_contract::UiState;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::time::Instant;

/// The app server as the owner sees it: requests on the call's own IO.
pub(crate) trait AppServer {
    /// The call's thread, for `thread/realtime/appendText`.
    fn thread(&self) -> &str;
    /// Send one request and wait for its reply.
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error>;
    /// Route this server's `mcpServer/oauthLogin/completed` to the call; `None` stops routing.
    fn await_login(&mut self, name: Option<&str>);
}

/// Where the phone comes back and how long it may take.
#[derive(Clone)]
pub(crate) struct ConnectionsOptions {
    pub(crate) phone_port: u16,
    pub(crate) codex_port: u16,
    pub(crate) timeout: Duration,
    /// How often a `ChatGPT` link is checked while it waits.
    pub(crate) poll: Duration,
    pub(crate) address: Arc<dyn Fn() -> Result<String, Error> + Send + Sync>,
}

impl ConnectionsOptions {
    /// The firewall's phone port, the configured Codex port and timeout, and the Wi-Fi address.
    pub(crate) fn production(config: &echo_config::ConnectionsConfig) -> Self {
        Self {
            phone_port: echo_boot::firewall::CONNECT_CALLBACK_PORT,
            codex_port: config.codex_callback_port,
            timeout: Duration::from_secs(config.login_timeout_secs),
            poll: Duration::from_secs(5),
            address: Arc::new(|| crate::device_wifi::wifi_ipv4().map(|address| address.to_string())),
        }
    }
}

/// Copies the boot state to last-good after a connection changes.
pub(crate) type SaveHook = Arc<dyn Fn(Option<&mut Trace>) + Send + Sync>;

/// One sign-in waiting for the phone.
pub(super) struct Attempt {
    pub(super) id: String,
    /// The saved name, or a `ChatGPT` connector's app id.
    pub(super) name: String,
    pub(super) display: String,
    pub(super) deadline: Instant,
    pub(super) waiting: Waiting,
}

/// What a sign-in waits for.
pub(super) enum Waiting {
    /// Codex's login: the original QR details, the callback front and the
    /// URL's `state` for cancelling through Codex's listener.
    Device {
        authorization_url: Secret<String>,
        expires_at_unix: u64,
        state: String,
        front: CallbackFront,
    },
    /// The user linking a `ChatGPT` connector, checked at `next_poll`.
    ChatGpt { next_poll: Instant },
}

impl Attempt {
    pub(super) fn device_qr(&self) -> Option<UiState> {
        let Waiting::Device {
            authorization_url,
            expires_at_unix,
            ..
        } = &self.waiting
        else {
            return None;
        };
        Some(UiState::Connect {
            attempt_id: self.id.clone(),
            service: self.display.clone(),
            authorization_url: authorization_url.expose().clone(),
            expires_at_unix: *expires_at_unix,
            muted: false,
        })
    }

    /// When the owner next has work: a `ChatGPT` check or the deadline.
    fn due(&self) -> Instant {
        match self.waiting {
            Waiting::ChatGpt { next_poll } => next_poll.min(self.deadline),
            Waiting::Device { .. } => self.deadline,
        }
    }
}

pub(crate) struct Connections {
    pub(super) base: BridgeConfig,
    pub(super) options: ConnectionsOptions,
    /// Where the callback front's TLS pair is kept.
    pub(super) private: PathBuf,
    pub(super) presentation: Option<Presentation>,
    pub(super) trace: Option<Trace>,
    pub(super) save: SaveHook,
    pub(super) pending: Option<Attempt>,
    pub(super) attempts: u64,
    /// The Port OS grant owner: connecting Port OS starts its link (`login.rs`).
    pub(super) portos: Option<Arc<crate::bridge_mcp::Grant>>,
}

impl Connections {
    pub(crate) fn new(base: BridgeConfig, options: ConnectionsOptions, private: PathBuf, save: SaveHook) -> Self {
        Self {
            base,
            options,
            private,
            presentation: None,
            trace: None,
            save,
            pending: None,
            attempts: 0,
            portos: None,
        }
    }

    #[must_use]
    pub(crate) fn with_screen(mut self, presentation: Option<Presentation>, trace: Option<Trace>) -> Self {
        self.presentation = presentation;
        self.trace = trace;
        self
    }

    #[must_use]
    pub(crate) fn with_portos(mut self, grant: Option<Arc<crate::bridge_mcp::Grant>>) -> Self {
        self.portos = grant;
        self
    }

    /// A sign-in is waiting for the phone; an idle session stays open for it.
    pub(crate) fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// When the waiting sign-in times out or is next checked.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(Attempt::due)
    }

    /// Answer one tool call.
    pub(crate) async fn handle(&mut self, app: &mut impl AppServer, request: ConnectionRequest) {
        let result = Box::pin(self.call(app, request.tool, &request.args)).await;
        let _ = request.reply.send(result);
    }

    pub(crate) async fn call(&mut self, app: &mut impl AppServer, tool: ConnectionTool, args: &Value) -> ToolResult {
        let fields = |names: &[&str]| {
            args.as_object()
                .is_some_and(|object| object.keys().all(|key| names.contains(&key.as_str())))
        };
        match tool {
            ConnectionTool::List if fields(&[]) => self.list(app).await,
            ConnectionTool::Connect if fields(&["name", "url"]) => match text(args, "name") {
                Some(name) => self.connect(app, name, text(args, "url")).await,
                None => refused("Say which service to connect."),
            },
            ConnectionTool::Status if fields(&[]) => self.status(),
            ConnectionTool::Cancel if fields(&[]) => self.cancel(app).await,
            ConnectionTool::Disconnect if fields(&["name"]) => match text(args, "name") {
                Some(name) => self.disconnect(app, name).await,
                None => refused("Say which service to disconnect."),
            },
            ConnectionTool::Approval if fields(&["name", "mode"]) => self.approval_call(app, args).await,
            _ => refused("Those arguments are not accepted."),
        }
    }

    async fn approval_call(&mut self, app: &mut impl AppServer, args: &Value) -> ToolResult {
        let mode = match text(args, "mode") {
            Some("approve") => ApprovalMode::Approve,
            Some("read_only") => ApprovalMode::ReadOnly,
            _ => return refused("The mode is approve or read_only."),
        };
        match text(args, "name") {
            Some(name) => self.approval(app, name, mode).await,
            None => refused("Say which service."),
        }
    }

    /// Which source a spoken name or URL belongs to: Port OS, then the
    /// device for an address or a saved device entry (a pin), then `ChatGPT`
    /// with `ChatGPT` sign-in, then the device catalog. `connect_chatgpt`
    /// falls back to the device catalog for a name `ChatGPT` does not have.
    pub(super) fn source(&self, spoken: &str, url: Option<&str>) -> ConnectionSource {
        let name = normal(spoken);
        let portos = portos_name(&self.base);
        let pinned = || {
            self.resolve(spoken)
                .is_some_and(|name| self.saved().iter().any(|saved| saved.name == name))
        };
        if matches!(name.as_str(), "portos" | "port os" | "port_os") || portos == Some(name.as_str()) {
            ConnectionSource::PortOs
        } else if url.is_some() || pinned() {
            ConnectionSource::Device
        } else if self.chatgpt_signed_in() || self.resolve(spoken).is_none() {
            ConnectionSource::ChatGpt
        } else {
            ConnectionSource::Device
        }
    }

    /// The catalog or saved name a spoken name means.
    pub(super) fn resolve(&self, spoken: &str) -> Option<String> {
        let name = normal(spoken);
        let catalog = connection_catalog().iter().find(|entry| {
            entry.name == name
                || entry.display_name.to_lowercase() == name
                || entry.aliases.iter().any(|alias| alias.to_lowercase() == name)
        });
        catalog.map(|entry| entry.name.clone()).or_else(|| {
            self.saved()
                .into_iter()
                .find(|saved| saved.name == name)
                .map(|saved| saved.name)
        })
    }

    /// The saved connections as resolved now; a refused list is none.
    pub(super) fn saved(&self) -> Vec<Connection> {
        self.base.saved_connections().unwrap_or_default()
    }

    pub(super) fn display(name: &str) -> String {
        connection_catalog()
            .iter()
            .find(|entry| entry.name == name)
            .map_or_else(|| name.to_owned(), |entry| entry.display_name.clone())
    }

    fn overlay_path(&self) -> Result<PathBuf, Error> {
        Ok(self
            .base
            .home
            .as_ref()
            .ok_or(Error::Unavailable)?
            .dir
            .join("settings.toml"))
    }

    pub(super) fn overlay(&self) -> Result<SettingsOverlay, Error> {
        let path = self.overlay_path()?;
        match std::fs::read_to_string(&path) {
            Ok(text) => SettingsOverlay::from_toml_str(&text).map_err(|_| Error::Input),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(SettingsOverlay::default()),
            Err(_) => Err(Error::Unavailable),
        }
    }

    /// Replace the overlay's list, validated against the base config first.
    /// Returns whether the file changed.
    pub(super) fn write_list(&self, list: Vec<SettingsConnection>) -> Result<bool, Error> {
        let overlay = self.overlay()?;
        if overlay.connections() == list.as_slice() {
            return Ok(false);
        }
        let candidate = overlay.with_connections(list);
        candidate.apply_to(&self.base).map_err(|_| Error::Input)?;
        let text = candidate.to_toml_string().map_err(|_| Error::Input)?;
        crate::bridge_state::store_io::write_atomic(&self.overlay_path()?, text.as_bytes(), 0o600)
            .map_err(|_| Error::Unavailable)?;
        Ok(true)
    }

    /// Write the saved list into the app server's config, then reload.
    pub(super) async fn render(&self, app: &mut impl AppServer, callback: Option<&str>) -> Result<(), Error> {
        let params = config_edits(&self.base, callback, self.options.codex_port);
        app.request("config/batchWrite", params).await?;
        app.request("config/mcpServer/reload", Value::Null).await?;
        Ok(())
    }

    pub(super) fn codex_home(&self) -> Option<PathBuf> {
        self.base.codex.home.clone()
    }

    pub(super) fn record(&mut self, event: &str, fields: Value) {
        if let Some(trace) = &mut self.trace {
            let _ = trace.record(event, None, fields);
        }
    }

    pub(super) fn saved_to_last_good(&mut self) {
        (self.save)(self.trace.as_mut());
    }

    async fn list(&mut self, app: &mut impl AppServer) -> ToolResult {
        let rows = statuses(app).await;
        let saved = self.saved();
        let pending = self.pending.as_ref().map(|attempt| attempt.name.clone());
        let connecting = |name: &str| pending.as_deref() == Some(name);
        let mut entries = Vec::new();
        let more = self.chatgpt_rows(app, &mut entries).await;
        for connection in &saved {
            let state = match &rows {
                _ if connecting(&connection.name) => "connecting",
                Ok(rows) => state_of(rows.iter().find(|row| row["name"] == connection.name.as_str())),
                Err(_) => "error",
            };
            let source = match connection.source {
                echo_config::ConnectionSource::Catalog => "catalog",
                echo_config::ConnectionSource::User => "user",
            };
            entries.push(row(&connection.name, &connection.display_name, source, state));
        }
        for entry in connection_catalog() {
            if !saved.iter().any(|connection| connection.name == entry.name) {
                let state = if connecting(&entry.name) {
                    "connecting"
                } else {
                    "available"
                };
                entries.push(row(&entry.name, &entry.display_name, "catalog", state));
            }
        }
        let spoken: Vec<String> = entries
            .iter()
            .map(|entry| {
                format!(
                    "{}{} {}",
                    entry["display_name"].as_str().unwrap_or_default(),
                    if entry["source"] == "chatgpt" {
                        " through ChatGPT"
                    } else {
                        ""
                    },
                    entry["state"].as_str().unwrap_or_default()
                )
            })
            .collect();
        let more = match more {
            0 => String::new(),
            more => format!(" ChatGPT has {more} more connectors."),
        };
        ToolResult {
            content: json!({"text": format!("Connections: {}.{more}", spoken.join(", ")), "connections": entries}),
            is_error: false,
        }
    }

    pub(super) fn status(&self) -> ToolResult {
        match &self.pending {
            Some(attempt) => {
                let left = attempt
                    .deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs()
                    .div_ceil(60)
                    .max(1);
                said(format!(
                    "The QR code for {} is on the screen, waiting for the phone: about {left} minute{} left.",
                    attempt.display,
                    if left == 1 { "" } else { "s" }
                ))
            }
            None => said("No sign-in is waiting."),
        }
    }

    async fn disconnect(&mut self, app: &mut impl AppServer, spoken: &str) -> ToolResult {
        let Some(name) = self
            .resolve(spoken)
            .filter(|name| self.saved().iter().any(|saved| &saved.name == name))
        else {
            return Box::pin(self.disconnect_chatgpt(app, spoken)).await;
        };
        if self.pending.as_ref().is_some_and(|attempt| attempt.name == name) {
            self.abandon(app, "disconnect").await;
            self.show(None, None);
        }
        let list = self
            .overlay()
            .map_or_else(|_| Vec::new(), |overlay| overlay.connections().to_vec());
        let display = Self::display(&name);
        if self
            .write_list(list.into_iter().filter(|entry| entry.name != name).collect())
            .is_err()
            || self.render(app, None).await.is_err()
        {
            return refused(format!("{display} could not be disconnected."));
        }
        let removed = self
            .codex_home()
            .map_or(Ok(0), |home| credentials::remove_server_tokens(&home, &name));
        self.record(
            "connection.disconnect",
            json!({"name": name, "tokens_removed": removed.as_ref().ok()}),
        );
        self.saved_to_last_good();
        said(format!("{display} is disconnected."))
    }

    async fn approval(&mut self, app: &mut impl AppServer, spoken: &str, mode: ApprovalMode) -> ToolResult {
        let device = self
            .resolve(spoken)
            .filter(|name| self.saved().iter().any(|saved| &saved.name == name));
        let Some((name, display)) = device
            .map(|name| {
                let display = Self::display(&name);
                (name, display)
            })
            .or_else(|| self.saved_chatgpt(spoken).map(|app| (app.id, app.display_name)))
        else {
            return refused("Connect that service first.");
        };
        let list = self
            .overlay()
            .map_or_else(|_| Vec::new(), |overlay| overlay.connections().to_vec());
        let list = list
            .into_iter()
            .map(|mut entry| {
                if entry.name == name {
                    entry.approval = Some(mode);
                }
                entry
            })
            .collect();
        if self.write_list(list).is_err() || self.render(app, None).await.is_err() {
            return refused(format!("The setting for {display} could not be saved."));
        }
        self.record("connection.approval", json!({"name": name, "mode": mode.codex_mode()}));
        said(match mode {
            ApprovalMode::Approve => format!("{display}'s tools now run without asking."),
            ApprovalMode::ReadOnly => format!("{display} is read only now: its write tools are refused."),
        })
    }
}

/// Read every server's auth state, a few pages at most.
async fn statuses(app: &mut impl AppServer) -> Result<Vec<Value>, Error> {
    let mut data = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..4 {
        let mut params = json!({"detail": "toolsAndAuthOnly", "limit": 50});
        if let Some(cursor) = &cursor {
            params["cursor"] = json!(cursor);
        }
        let page = app.request("mcpServerStatus/list", params).await?;
        data.extend(page["data"].as_array().cloned().unwrap_or_default());
        match page["nextCursor"].as_str() {
            Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
            _ => break,
        }
    }
    Ok(data)
}

/// A saved server's state from its status row; no row is not signed in.
fn state_of(row: Option<&Value>) -> &'static str {
    let Some(row) = row else {
        return "needs_sign_in";
    };
    match (row["runtimeStatus"].as_str(), row["authStatus"].as_str()) {
        (Some("failed"), _) => "error",
        (Some("authenticationRequired"), _) | (_, Some("notLoggedIn" | "unknown") | None) => "needs_sign_in",
        _ => "connected",
    }
}

/// One row of `list_connections`.
fn row(name: &str, display: &str, source: &str, state: &str) -> Value {
    json!({"name": name, "display_name": display, "source": source, "state": state})
}

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// One row of `list_connections`, for `chatgpt.rs`.
pub(super) fn list_row(name: &str, display: &str, source: &str, state: &str) -> Value {
    row(name, display, source, state)
}

pub(super) fn normal(spoken: &str) -> String {
    spoken.trim().to_lowercase()
}

/// The active Port OS server's name, which no connection may take.
pub(super) fn portos_name(base: &BridgeConfig) -> Option<&str> {
    base.mcp
        .server
        .first()
        .filter(|server| server.auth == echo_config::McpAuth::PortosDeviceCode)
        .map(|server| server.name.as_str())
}
