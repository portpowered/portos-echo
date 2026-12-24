//! The owner's world for T3: a fake app server that records each request with
//! what was true when it came (the overlay, a listening front, stored tokens), a
//! fake Codex listener for cancellations, the screen's states and a trace.
use super::super::{
    credentials,
    driver::{ConnectionDriver, Outgoing},
    fixed_name::NameOptions,
    owner::{AppServer, Connections, ConnectionsOptions},
    signin::{ConnectionDesk, keys::Keys},
    tools::ConnectionTool,
    witness::{Fronts, PhonePort},
};
use crate::{Error, bridge_mcp::bridge_presentation::Presentation, bridge_trace::Trace};
use echo_agent_api::ToolResult;
use echo_config::{AgentTools, BridgeConfig, HomeConfig, LiveMode, SettingsConnection, SettingsOverlay};
use echo_screen_contract::UiState;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

pub(super) const THREAD: &str = "thread-connections";
pub(super) const STATE: &str = "st4te-Xy_9";
pub(super) const DOCS: &str = "https://mcp.example.test/mcp"; // lint-rules: allow-literal synthetic connection, never contacted

/// The authorization URL the fake app server hands out.
pub(super) fn login_url() -> String {
    format!("https://auth.example.test/authorize?client_id=c&state={STATE}&scope=read") // lint-rules: allow-literal synthetic authorization URL, never contacted
}

/// One request as the app server saw it.
pub(super) struct Seen {
    pub(super) method: String,
    pub(super) params: Value,
    pub(super) overlay: String,
    pub(super) phone_open: bool,
    pub(super) notion_tokens: bool,
}

pub(super) struct FakeApp {
    pub(super) seen: Vec<Seen>,
    pub(super) logins: Vec<Option<String>>,
    pub(super) statuses: Vec<Value>,
    /// `ChatGPT`'s directory as `app/list` gives it, one page.
    pub(super) directory: Vec<Value>,
    /// This app id turns linked from the given `app/list` request on (1-based).
    pub(super) links: Option<(String, usize)>,
    /// What `app/installed` answers.
    pub(super) installed: Vec<Value>,
    home: PathBuf,
    codex_home: PathBuf,
    fronts: Fronts,
}

impl AppServer for FakeApp {
    fn thread(&self) -> &str {
        THREAD
    }

    fn request(&mut self, method: &str, params: Value) -> impl Future<Output = Result<Value, Error>> {
        self.seen.push(Seen {
            method: method.into(),
            params,
            overlay: std::fs::read_to_string(self.home.join("settings.toml")).unwrap_or_default(),
            phone_open: self.fronts.listening(),
            notion_tokens: credentials::has_server_tokens(&self.codex_home, "notion"),
        });
        std::future::ready(Ok(match method {
            "mcpServer/oauth/login" => json!({"authorizationUrl": login_url()}),
            "mcpServerStatus/list" => json!({"data": self.statuses, "nextCursor": null}),
            "app/list" => json!({"data": self.listed(), "nextCursor": null}),
            "app/installed" => json!({"apps": self.installed}),
            _ => json!({}),
        }))
    }

    fn await_login(&mut self, name: Option<&str>) {
        self.logins.push(name.map(String::from));
    }
}

impl FakeApp {
    fn new(home: PathBuf, codex_home: PathBuf, fronts: Fronts) -> Self {
        Self {
            seen: Vec::new(),
            logins: Vec::new(),
            statuses: Vec::new(),
            directory: Vec::new(),
            links: None,
            installed: Vec::new(),
            home,
            codex_home,
            fronts,
        }
    }

    pub(super) fn methods(&self) -> Vec<&str> {
        self.seen.iter().map(|seen| seen.method.as_str()).collect()
    }

    /// The directory now: the linking app turns accessible once enough lists came.
    fn listed(&self) -> Vec<Value> {
        let lists = self.seen.iter().filter(|seen| seen.method == "app/list").count();
        let mut directory = self.directory.clone();
        if let Some((id, from)) = &self.links
            && lists >= *from
        {
            for app in &mut directory {
                if app["id"] == id.as_str() {
                    app["isAccessible"] = true.into();
                }
            }
        }
        directory
    }

    /// The last request with this method.
    pub(super) fn last(&self, method: &str) -> &Seen {
        self.seen.iter().rev().find(|seen| seen.method == method).unwrap()
    }
}

/// One value of a `config/batchWrite` edit.
pub(super) fn edit<'a>(params: &'a Value, key: &str) -> Option<&'a Value> {
    params["edits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edit| edit["keyPath"] == key)
        .map(|edit| &edit["value"])
}

pub(super) struct World {
    pub(super) owner: Option<Connections>,
    pub(super) app: FakeApp,
    pub(super) presentation: Presentation,
    pub(super) screen: mpsc::Receiver<UiState>,
    pub(super) codex: mpsc::UnboundedReceiver<String>,
    pub(super) phone_port: u16,
    pub(super) saves: Arc<AtomicU32>,
    codex_home: PathBuf,
    root: tempfile::TempDir,
    _phone: PhonePort,
}

/// The directory the bridge gives embedded Codex as `CODEX_HOME`: where Codex
/// writes connection tokens, so where the owner must find and remove them.
pub(super) fn resolved_codex_home(config: &BridgeConfig) -> PathBuf {
    let vars = crate::codex_env::codex_env(&config.codex).unwrap();
    let (_, home) = vars.into_iter().find(|(key, _)| *key == "CODEX_HOME").unwrap();
    PathBuf::from(home)
}

/// The owner with a home, a Codex home and the phone port free, signed in
/// with an API key (no `ChatGPT` connectors). Without an address the Echo is
/// not on Wi-Fi.
pub(super) async fn world(address: Option<&'static str>, timeout: Duration) -> World {
    world_in(LiveMode::ApiKey, address, timeout).await
}

/// The same owner signed in with `ChatGPT`, checking links every 100 ms.
pub(super) async fn chatgpt_world(address: Option<&'static str>, timeout: Duration) -> World {
    world_in(LiveMode::Chatgpt, address, timeout).await
}

async fn world_in(mode: LiveMode, address: Option<&'static str>, timeout: Duration) -> World {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let codex_home = root.path().join("codex");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&codex_home).unwrap();
    let text = include_str!("../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    config.live.mode = mode;
    config.home = Some(HomeConfig {
        dir: home.clone(),
        agent_tools: AgentTools::default(),
    });
    config.codex.home = Some(codex_home);
    let codex_home = resolved_codex_home(&config);
    let (codex_port, codex) = super::front::fake_codex(200).await;
    let phone = PhonePort::reserve().unwrap();
    let phone_port = phone.port();
    let (sender, fronts) = Fronts::new();
    let options = ConnectionsOptions {
        phone_port,
        codex_port,
        timeout,
        poll: Duration::from_millis(100),
        address: Arc::new(move || address.map(String::from).ok_or(Error::Unavailable)),
        // This world's own port on the group, and no client document.
        name: NameOptions {
            group: SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), phone_port),
            document: "http://127.0.0.1:1/client.json".into(), // lint-rules: allow-literal a closed loopback port
        },
        fronts: Some(sender),
    };
    let saves = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&saves);
    let save = Arc::new(move |_: Option<&mut Trace>| {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let (states, screen) = mpsc::channel(64);
    let presentation = Presentation::new(Some(states));
    let label = if mode == LiveMode::Chatgpt {
        "chatgpt"
    } else {
        "api_key"
    };
    let trace = Trace::open(&root.path().join("trace"), label).unwrap();
    let owner = Connections::new(config, options, root.path().to_path_buf(), save)
        .with_screen(Some(presentation.clone()), Some(trace));
    World {
        owner: Some(owner),
        app: FakeApp::new(home, codex_home.clone(), fronts),
        presentation,
        screen,
        codex,
        phone_port,
        saves,
        codex_home,
        root,
        _phone: phone,
    }
}

impl World {
    pub(super) fn owner(&mut self) -> &mut Connections {
        self.owner.as_mut().unwrap()
    }

    pub(super) async fn call(&mut self, tool: ConnectionTool, args: Value) -> ToolResult {
        let owner = self.owner.as_mut().unwrap();
        owner.call(&mut self.app, tool, &args).await
    }

    /// Pretend Codex already runs with this value as every connection secret.
    pub(super) fn applied(&mut self, secret: &'static str) {
        let environment = Arc::new(move |_: &str| Some(secret.into()));
        self.owner().keys = Keys::with_environment(self.root.path(), environment);
    }

    /// The Settings page's owner on the same files and board.
    pub(super) fn desk(&mut self) -> ConnectionDesk {
        let private = self.root.path().to_path_buf();
        let owner = self.owner();
        ConnectionDesk::new(
            owner.base.clone(),
            owner.options.clone(),
            private,
            Arc::new(|_: Option<&mut Trace>| ()),
            owner.board.clone(),
        )
    }

    /// Run the owner until its waiting sign-in reports something, and act on it.
    pub(super) async fn react(&mut self) {
        let owner = self.owner.as_mut().unwrap();
        let event = owner.event().await;
        owner.act(&mut self.app, event).await;
    }

    pub(super) fn key_file(&self, name: &str) -> PathBuf {
        self.root.path().join("connections").join(name)
    }

    /// Whether a callback front the owner opened still listens for the phone.
    pub(super) fn phone_open(&mut self) -> bool {
        self.app.fronts.listening()
    }

    pub(super) fn text(result: &ToolResult) -> &str {
        result.content["text"].as_str().unwrap()
    }

    pub(super) fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    pub(super) fn saved(&self) -> Vec<SettingsConnection> {
        let text = std::fs::read_to_string(self.home().join("settings.toml")).unwrap_or_default();
        SettingsOverlay::from_toml_str(&text).unwrap().connections().to_vec()
    }

    pub(super) fn save_list(&self, list: Vec<SettingsConnection>) {
        let text = SettingsOverlay::default()
            .with_connections(list)
            .to_toml_string()
            .unwrap();
        std::fs::write(self.home().join("settings.toml"), text).unwrap();
    }

    pub(super) fn write_tokens(&self, text: &str) {
        std::fs::write(credentials::file(&self.codex_home), text).unwrap();
    }

    pub(super) fn tokens(&self) -> String {
        std::fs::read_to_string(credentials::file(&self.codex_home)).unwrap()
    }

    /// Every trace row with this event.
    pub(super) fn rows(&self, event: &str) -> Vec<Value> {
        trace_rows(self.root.path(), event)
    }

    pub(super) fn trace_text(&self) -> String {
        std::fs::read_to_string(self.root.path().join("trace")).unwrap()
    }

    /// The screen states sent so far, oldest first.
    pub(super) fn screens(&mut self) -> Vec<UiState> {
        let mut states = Vec::new();
        while let Ok(state) = self.screen.try_recv() {
            states.push(state);
        }
        states
    }

    /// The next request line the Codex listener got.
    pub(super) async fn codex_line(&mut self) -> String {
        self.codex.recv().await.unwrap()
    }

    pub(super) fn codex_quiet(&mut self) -> bool {
        self.codex.try_recv().is_err()
    }
}

fn trace_rows(root: &Path, event: &str) -> Vec<Value> {
    std::fs::read_to_string(root.join("trace"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

/// The denial the owner gives Codex's listener for the fake login.
pub(super) fn denial() -> String {
    format!("GET /callback?error=access_denied&state={STATE} HTTP/1.1")
}

/// Act as the call for the driver until `done` holds: start each request on
/// the fake app server and hand its reply back. `done` is checked after every
/// step, so work that finishes with nothing more to send is seen too.
pub(super) async fn pump(driver: &mut ConnectionDriver, app: &mut FakeApp, done: impl Fn(&ConnectionDriver) -> bool) {
    while !done(driver) {
        match driver.step().await {
            Some(Outgoing::Request { method, params }) => {
                let reply = app.request(&method, params).await;
                driver.reply(reply);
            }
            Some(Outgoing::Login(name)) => app.await_login(name.as_deref()),
            None => (),
        }
    }
}
