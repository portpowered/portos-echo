//! The connections owner: one per call, beside the call's tool session. It
//! keeps the saved list in the home overlay, renders it into the app server's
//! config and holds at most one sign-in waiting for the phone (`login.rs`) or
//! for the user to link a `ChatGPT` connector (`chatgpt.rs`).
//! Tool text and traces carry names and states only, never a URL or `state`.
use super::{
    callback_front::FrontWatch,
    credentials,
    fixed_name::{Callback, NameOptions},
    signin::{
        ConnectionBoard,
        attempt::{Attempt, Event},
        keys::Keys,
        standing::word,
    },
    tools::{ConnectionRequest, ConnectionSource, ConnectionTool, refused, said},
};
use crate::{Error, bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_agent_api::ToolResult;
use echo_config::{
    ApprovalMode, BridgeConfig, CatalogEntry, Connection, SettingsConnection, SettingsOverlay, connection_catalog,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{sync::mpsc, time::Instant};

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
pub struct ConnectionsOptions {
    pub phone_port: u16,
    pub codex_port: u16,
    pub timeout: Duration,
    /// How often a `ChatGPT` link is checked while it waits.
    pub poll: Duration,
    pub address: Arc<dyn Fn() -> Result<String, Error> + Send + Sync>,
    /// The fixed sign-in name's group and client document.
    pub(crate) name: NameOptions,
    /// Each callback front the owner opens is reported here. The bridge
    /// leaves it unset; T3 tests and the witness watch whether a front listens.
    pub(crate) fronts: Option<mpsc::UnboundedSender<FrontWatch>>,
}

impl ConnectionsOptions {
    /// The firewall's phone port, the configured Codex port and timeout, and the Wi-Fi address.
    #[must_use]
    pub fn production(config: &echo_config::ConnectionsConfig) -> Self {
        Self {
            phone_port: echo_boot::firewall::CONNECT_CALLBACK_PORT,
            codex_port: config.codex_callback_port,
            timeout: Duration::from_secs(config.login_timeout_secs),
            poll: Duration::from_secs(5),
            address: Arc::new(|| crate::device_wifi::wifi_ipv4().map(|address| address.to_string())),
            name: NameOptions::default(),
            fronts: None,
        }
    }
}

/// Copies the boot state to last-good after a connection changes.
pub type SaveHook = Arc<dyn Fn(Option<&mut Trace>) + Send + Sync>;

pub struct Connections {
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
    /// Stored keys and own apps (`signin/keys.rs`).
    pub(super) keys: Keys,
    /// What the bridge's other owner, a call's or the Settings page's, knows too.
    pub(super) board: ConnectionBoard,
}

impl Connections {
    pub fn new(base: BridgeConfig, options: ConnectionsOptions, private: PathBuf, save: SaveHook) -> Self {
        Self {
            keys: Keys::new(&private),
            board: ConnectionBoard::current(),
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
    pub fn with_screen(mut self, presentation: Option<Presentation>, trace: Option<Trace>) -> Self {
        self.presentation = presentation;
        self.trace = trace;
        self
    }

    #[must_use]
    pub fn with_portos(mut self, grant: Option<Arc<crate::bridge_mcp::Grant>>) -> Self {
        self.portos = grant;
        self
    }

    /// A sign-in is waiting for the phone; an idle session stays open for it.
    #[must_use]
    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// When the waiting sign-in times out or is next checked.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(Attempt::due)
    }

    /// What the waiting sign-in reports next, besides its deadline and Codex's
    /// completion; pending without one. Cancellation safe.
    pub(super) async fn event(&mut self) -> Event {
        match &mut self.pending {
            Some(attempt) => attempt.event().await,
            None => std::future::pending().await,
        }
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
        let offered = self.offered().into_iter().find(|entry| means(entry, &name));
        offered.map(|entry| entry.name.clone()).or_else(|| {
            self.saved()
                .into_iter()
                .find(|saved| saved.name == name)
                .map(|saved| saved.name)
        })
    }

    /// The catalog's services, less any whose name a server of the user's own
    /// already has: that name is the user's, not the service.
    pub(super) fn offered(&self) -> Vec<&'static CatalogEntry> {
        let saved = self.saved();
        let taken = |entry: &CatalogEntry| {
            let own = |saved: &Connection| saved.source == echo_config::ConnectionSource::User;
            saved.iter().any(|saved| own(saved) && saved.name == entry.name)
        };
        connection_catalog().iter().filter(|entry| !taken(entry)).collect()
    }

    /// The saved connections as resolved now; a refused list is none.
    pub(super) fn saved(&self) -> Vec<Connection> {
        self.base.saved_connections().unwrap_or_default()
    }

    pub(super) fn display(&self, name: &str) -> String {
        self.offered()
            .into_iter()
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

    /// The overlay with this list, validated against the base config.
    pub(super) fn candidate(&self, list: Vec<SettingsConnection>) -> Result<SettingsOverlay, Error> {
        let candidate = self.overlay()?.with_connections(list);
        candidate.apply_to(&self.base).map_err(|_| Error::Input)?;
        Ok(candidate)
    }

    /// Replace the overlay's list. Returns whether the file changed.
    pub(super) fn write_list(&self, list: Vec<SettingsConnection>) -> Result<bool, Error> {
        if self.overlay()?.connections() == list.as_slice() {
            return Ok(false);
        }
        let candidate = self.candidate(list)?;
        let text = candidate.to_toml_string().map_err(|_| Error::Input)?;
        crate::bridge_state::store_io::write_atomic(&self.overlay_path()?, text.as_bytes(), 0o600)
            .map_err(|_| Error::Unavailable)?;
        Ok(true)
    }

    /// Write the saved list into the app server's config, then reload.
    pub(super) async fn render(&self, app: &mut impl AppServer, callback: Option<&Callback>) -> Result<(), Error> {
        let params = self.edits(callback);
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
        let answered = self.observe(app).await.is_ok();
        let saved = self.saved();
        let pending = self.pending.as_ref().map(|attempt| attempt.name.clone());
        let connecting = |name: &str| pending.as_deref() == Some(name);
        let mut entries = Vec::new();
        let more = self.chatgpt_rows(app, &mut entries).await;
        for connection in &saved {
            let state = if connecting(&connection.name) {
                "connecting"
            } else if answered {
                word(self.standing(connection))
            } else {
                "error"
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
                let left = attempt.minutes();
                said(format!(
                    "The QR code for {} is on the screen, waiting for the phone: about {left} minute{} left.",
                    attempt.display,
                    if left == 1 { "" } else { "s" }
                ))
            }
            None => said("No sign-in is waiting."),
        }
    }

    pub(super) async fn disconnect(&mut self, app: &mut impl AppServer, spoken: &str) -> ToolResult {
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
        let display = self.display(&name);
        let rest = list.into_iter().filter(|entry| entry.name != name).collect();
        if self.write_list(rest).is_err() || self.forget_secret(&name).is_err() || self.render(app, None).await.is_err()
        {
            return refused(format!("{display} could not be disconnected."));
        }
        let removed = self
            .codex_home()
            .map_or(Ok(0), |home| credentials::remove_server_tokens(&home, &name));
        self.board.unobserve(&name);
        self.record(
            "connection.disconnect",
            json!({"name": name, "tokens_removed": removed.as_ref().ok()}),
        );
        self.saved_to_last_good();
        said(format!("{display} is disconnected."))
    }

    pub(super) async fn approval(&mut self, app: &mut impl AppServer, spoken: &str, mode: ApprovalMode) -> ToolResult {
        let device = self
            .resolve(spoken)
            .filter(|name| self.saved().iter().any(|saved| &saved.name == name));
        let Some((name, display)) = device
            .map(|name| {
                let display = self.display(&name);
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

/// Whether this spoken name, as [`normal`] gives it, is the catalog service's.
pub(super) fn means(entry: &CatalogEntry, name: &str) -> bool {
    entry.name == name
        || entry.display_name.to_lowercase() == name
        || entry.aliases.iter().any(|alias| alias.to_lowercase() == name)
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

/// Whether Codex holds tokens for this server.
pub(super) fn saved_tokens(home: &std::path::Path, name: &str) -> bool {
    credentials::has_server_tokens(home, name)
}

pub(super) async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
