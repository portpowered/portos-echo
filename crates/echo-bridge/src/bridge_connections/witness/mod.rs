//! T3 witness (MCP connections plan, Task 9): the real connections owner over
//! an embedded app server's IO, for the pinned sign-in journey in
//! `tests/pinned_media/voice/connections_journey.rs`. The journey drives the
//! owner directly; the call's tool session (`driver`) has its own unit tests.
//! Not a product surface: the bridge never constructs it.
use super::{
    credentials,
    owner::{AppServer, Connections, ConnectionsOptions},
    tools::ConnectionTool,
};
use crate::{Error, bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_codex::codex_supervisor::LocalIo;
use echo_config::BridgeConfig;
use echo_screen_contract::UiState;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;

/// Where the owner keeps its files and where the phone comes back.
pub struct Setup {
    /// `home` holds the settings overlay; `codex.home` is the app server's home.
    pub config: BridgeConfig,
    /// Where the callback front's TLS pair is kept.
    pub private: PathBuf,
    /// The bridge trace file.
    pub trace: PathBuf,
    /// The callback front's port, as the phone reaches it.
    pub phone_port: u16,
    /// Codex's own loopback callback listener.
    pub codex_port: u16,
    /// How long a sign-in waits for the phone.
    pub timeout: Duration,
    /// The Echo's Wi-Fi address in the callback URL.
    pub address: String,
}

/// The connections owner with its screen frames and trace.
pub struct Owner {
    connections: Connections,
    screen: mpsc::Receiver<UiState>,
}

impl Owner {
    /// # Errors
    /// The trace cannot be opened.
    pub fn new(setup: Setup) -> Result<Self, Error> {
        let address = setup.address;
        let options = ConnectionsOptions {
            phone_port: setup.phone_port,
            codex_port: setup.codex_port,
            timeout: setup.timeout,
            poll: Duration::from_secs(5),
            address: Arc::new(move || Ok(address.clone())),
        };
        let (states, screen) = mpsc::channel(64);
        let trace = Trace::open(&setup.trace, "chatgpt")?;
        let connections = Connections::new(
            setup.config,
            options,
            setup.private,
            Arc::new(|_: Option<&mut Trace>| ()),
        )
        .with_screen(Some(Presentation::new(Some(states))), Some(trace));
        Ok(Self { connections, screen })
    }

    /// One connection tool call by its runner name: the result's content and
    /// whether it is an error. `thread` receives the owner's announcements.
    ///
    /// # Errors
    /// `tool` is not a connection tool.
    pub async fn call(
        &mut self,
        io: &mut LocalIo,
        thread: &str,
        tool: &str,
        args: &Value,
    ) -> Result<(Value, bool), Error> {
        let tool = ConnectionTool::named(tool).ok_or(Error::Input)?;
        let mut app = Rpc { io, thread };
        let result = Box::pin(self.connections.call(&mut app, tool, args)).await;
        Ok((result.content, result.is_error))
    }

    /// Codex reported `mcpServer/oauthLogin/completed` for `name`.
    pub async fn login_completed(&mut self, io: &mut LocalIo, thread: &str, name: &str, success: bool) {
        let mut app = Rpc { io, thread };
        Box::pin(self.connections.login_completed(&mut app, name, success)).await;
    }

    /// Every screen state published since the last read.
    pub fn screens(&mut self) -> Vec<UiState> {
        let mut states = Vec::new();
        while let Ok(state) = self.screen.try_recv() {
            states.push(state);
        }
        states
    }

    /// Whether the app server's credential file holds an entry for `name`.
    #[must_use]
    pub fn stored_tokens(codex_home: &Path, name: &str) -> bool {
        credentials::has_server_tokens(codex_home, name)
    }
}

/// The owner's requests on the journey's own app-server IO.
struct Rpc<'a> {
    io: &'a mut LocalIo,
    thread: &'a str,
}

impl AppServer for Rpc<'_> {
    fn thread(&self) -> &str {
        self.thread
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let id = self.io.begin_request(method, &params).map_err(|_| Error::Unavailable)?;
        self.io.wait_reply(&id).await.map_err(|_| Error::Unavailable)
    }

    /// The journey reads the completion from the IO's events itself.
    fn await_login(&mut self, _name: Option<&str>) {}
}
