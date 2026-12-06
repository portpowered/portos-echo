//! T3 sign-in journey (MCP connections plan, Task 9): the pinned app server,
//! the real connections owner (through `connections_witness`), the spoof as
//! its own OAuth server and the bridge's TLS front at `echo.test`. The test
//! plays the phone; the fake Responses (Task 1's) scripts the runner.
//!
//! The catalog is static, so the spoof is connected by its address; before
//! that the list shows only catalog entries as `available`. Tokens claim 20 s,
//! under Codex's 30 s refresh skew, so every MCP request refreshes first: the
//! expiry in step 7 is reached by the next turn, not by waiting. No sleeps,
//! polls or wall-clock budgets; nextest's slow-timeout guards a hang.
use super::connection_direct::{
    fake::{Fake, Script},
    host,
};
use super::*;
use echo_bridge::connections_witness::{Owner, Setup};
use echo_codex::{codex_protocol::Message, codex_supervisor::Supervisor};
use echo_config::{AgentTools, BridgeConfig, HomeConfig};
use echo_screen_contract::UiState;
use echo_spoof_mcp::{Fault, Options, Spoof};
use std::net::{Ipv4Addr, SocketAddr};

const SPOOF: &str = "mcp__spoof";
const ADDRESS: &str = "echo.test";
const BACK: &str = "You can go back to your Echo.";
const WRITE: &str = "test.requires_approval";

/// Codex keeps MCP OAuth tokens in `$CODEX_HOME/.credentials.json` (falling
/// back to `~/.codex`), not in the home the app server is configured with. The
/// harness hands the child only the journey's root and no `CODEX_HOME`; the
/// bridge's own `prepare_codex_env` sets it, re-executing the child once, so
/// the tokens land in the configured home and never in the runner's.
#[tokio::test]
async fn t3_pinned_connections_journey() {
    const ROOT: &str = "ECHO_CONNECTIONS_JOURNEY_ROOT";
    let parent = tempfile::tempdir().unwrap();
    let env = [(ROOT, parent.path().as_os_str())];
    if run_isolated_with(module_path!(), "t3_pinned_connections_journey", &env).await {
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os(ROOT).unwrap());
    let codex = config(&root).codex;
    echo_bridge::bridge_operator::prepare_codex_env(&codex).unwrap();
    assert_eq!(
        std::env::var_os("CODEX_HOME"),
        codex.home.map(std::path::PathBuf::into_os_string)
    );
    Box::pin(journey(&root)).await;
}

struct Journey {
    fake: Fake,
    spoof: Spoof,
    codex: Supervisor,
    owner: Owner,
    /// Receives the owner's announcements; the runner turns use fresh threads.
    voice: String,
    phone_port: u16,
    /// Every tool result's content, as the runner would hear it.
    said: Vec<String>,
    root: std::path::PathBuf,
}

async fn journey(root: &Path) {
    let mut journey = Journey::start(root).await;
    journey.lists_catalog_only().await;
    let url = journey.connect().await;
    journey.phone_signs_in(&url).await;
    journey.runner_calls_directly().await;
    journey.read_only_refuses_writes().await;
    journey.expiry_needs_sign_in().await;
    journey.disconnect().await;
    journey.no_secret_leaks();
    journey.codex.shutdown().await.unwrap();
    journey.spoof.shutdown().await.unwrap();
}

impl Journey {
    async fn start(root: &Path) -> Self {
        let fake = Fake::start().await;
        fake.script(Script {
            namespace: SPOOF.to_owned(),
            turns: vec![
                ("one", vec!["echo", "requires_approval"]),
                ("two", vec!["requires_approval"]),
                ("three", vec!["echo"]),
            ],
        });
        let spoof = Spoof::start(Options {
            oauth_server: true,
            token_lifetime: Duration::from_secs(20),
            ..Options::default()
        })
        .await
        .unwrap();
        // ChatGPT mode keeps the app server in the base home the owner is given.
        let backend = (
            "chatgpt_base_url".to_owned(),
            format!("\"{}/backend-api\"", fake.backend),
        );
        // Every runner turn starts a fresh thread, whose first catalog waits
        // only 1 s for an optional server; the spoof refreshes its token
        // before listing, so under load it can miss that and drop its tools.
        // Zero waits for the server's own startup instead.
        let grace = ("mcp_optional_startup_grace_ms".to_owned(), "0".to_owned());
        let overrides = host::overrides(&fake.origin, false, SPOOF, vec![backend, grace]);
        let mut codex = host::launch(root, true, overrides).await;
        let voice = host::start_thread(codex.io().unwrap(), SPOOF).await;
        let phone_port = free_port();
        let owner = Owner::new(Setup {
            config: config(root),
            private: root.join("private"),
            trace: root.join("trace"),
            phone_port,
            codex_port: free_port(),
            timeout: Duration::from_secs(60),
            address: ADDRESS.to_owned(),
        })
        .unwrap();
        Self {
            fake,
            spoof,
            codex,
            owner,
            voice,
            phone_port,
            said: Vec::new(),
            root: root.to_owned(),
        }
    }

    /// One connection tool call that must succeed.
    async fn tool(&mut self, name: &str, args: Value) -> Value {
        let io = self.codex.io().unwrap();
        let (content, error) = self.owner.call(io, &self.voice, name, &args).await.unwrap();
        assert!(!error, "{name}: {content}");
        self.said.push(content.to_string());
        content
    }

    async fn states(&mut self) -> Vec<(String, String)> {
        let listed = self.tool("list_connections", json!({})).await;
        listed["connections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["name"].as_str().unwrap().to_owned(),
                    row["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Step 1.
    async fn lists_catalog_only(&mut self) {
        let states = self.states().await;
        assert!(states.iter().all(|(_, state)| state == "available"), "{states:?}");
        assert!(states.iter().any(|(name, _)| name == "notion"), "{states:?}");
        assert!(states.iter().all(|(name, _)| name != "spoof"), "{states:?}");
    }

    /// Step 2: the screen's QR code carries the spoof's authorization URL.
    async fn connect(&mut self) -> String {
        let url = self.spoof.url().to_owned();
        self.tool("connect_service", json!({"name":"spoof","url":url})).await;
        let authorize = format!("{}/authorize?", url.trim_end_matches("/mcp"));
        let screens = self.owner.screens();
        let url = screens.iter().find_map(|state| match state {
            UiState::Connect { authorization_url, .. } => Some(authorization_url.clone()),
            _ => None,
        });
        assert!(url.is_some(), "no connect frame: {screens:?}");
        let url = url.unwrap();
        assert!(url.starts_with(&authorize), "{url}");
        url
    }

    /// Steps 3 and 4: the phone follows the 302 to the front; Codex completes.
    async fn phone_signs_in(&mut self, url: &str) {
        let phone = reqwest::Client::builder()
            .no_proxy()
            .resolve(ADDRESS, SocketAddr::from((Ipv4Addr::LOCALHOST, self.phone_port)))
            .danger_accept_invalid_certs(true)
            .build()
            .unwrap();
        let page = phone.get(url).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(page.text().await.unwrap().contains(BACK));
        let success = completion(self.codex.io().unwrap()).await;
        assert!(success, "Codex did not finish the login");
        let io = self.codex.io().unwrap();
        self.owner.login_completed(io, &self.voice, "spoof", true).await;
        let done = self
            .owner
            .screens()
            .into_iter()
            .any(|state| matches!(state, UiState::ConnectDone { connected: true, .. }));
        assert!(done, "no ConnectDone{{connected:true}}");
        let phone_port = (Ipv4Addr::LOCALHOST, self.phone_port);
        assert!(
            tokio::net::TcpStream::connect(phone_port).await.is_err(),
            "front still open"
        );
        // The configured home's own `.credentials.json` holds them.
        assert!(Owner::stored_tokens(&self.codex_home(), "spoof"));
    }

    /// Step 5: both tools reach the spoof once, and nothing asks the client.
    async fn runner_calls_directly(&mut self) {
        let requests = self.turn("one").await;
        assert!(requests.is_empty(), "{requests:?}");
        assert_eq!(self.calls(), ["test.echo", WRITE]);
    }

    /// Step 6: read only refuses the destructive tool before the server.
    async fn read_only_refuses_writes(&mut self) {
        self.tool("set_connection_approval", json!({"name":"spoof","mode":"read_only"}))
            .await;
        let requests = self.turn("two").await;
        assert!(requests.is_empty(), "{requests:?}");
        assert_eq!(self.calls(), ["test.echo", WRITE]);
    }

    /// Step 7: after the server drops every token, the next runner turn's
    /// refresh is refused and Codex retires the stored refresh token; the
    /// turn's completion is the barrier, so one list must say sign in again.
    async fn expiry_needs_sign_in(&mut self) {
        self.spoof.set_fault(Fault::ExpireTokens).unwrap();
        let requests = self.turn("three").await;
        assert!(requests.is_empty(), "{requests:?}");
        assert_eq!(self.calls(), ["test.echo", WRITE], "an expired token reached a tool");
        let states = self.states().await;
        let spoof = states.iter().find(|(name, _)| name == "spoof");
        assert_eq!(
            spoof.map(|(_, state)| state.as_str()),
            Some("needs_sign_in"),
            "{states:?}"
        );
    }

    /// Step 8.
    async fn disconnect(&mut self) {
        self.tool("disconnect_service", json!({"name":"spoof"})).await;
        let params = json!({"detail":"toolsAndAuthOnly","limit":50});
        let listed = host::call(self.codex.io().unwrap(), "mcpServerStatus/list", &params)
            .await
            .unwrap();
        let names: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert!(!names.contains(&"spoof"), "{listed}");
        assert!(!Owner::stored_tokens(&self.codex_home(), "spoof"));
    }

    /// Step 9: no code, token or `state` in the trace or in what the runner heard.
    fn no_secret_leaks(&self) {
        let trace = std::fs::read_to_string(self.root.join("trace")).unwrap();
        assert!(trace.contains("connection.login"), "{trace}");
        let heard = self.said.join("\n");
        let secrets = self.spoof.issued_secrets().unwrap();
        assert!(secrets.len() >= 4, "code, state, access and refresh");
        for secret in &secrets {
            let value = secret.expose();
            assert!(!trace.contains(value.as_str()), "trace leaks an OAuth value");
            assert!(!heard.contains(value.as_str()), "a tool result leaks an OAuth value");
        }
    }

    /// One scripted runner turn on a fresh thread; returns the client requests.
    async fn turn(&mut self, marker: &str) -> Vec<String> {
        let io = self.codex.io().unwrap();
        let thread = host::start_thread(io, SPOOF).await;
        let mut requests = Vec::new();
        let turn = host::turn(io, &thread, marker, &mut requests).await;
        assert_eq!(turn["status"], "completed", "{turn}");
        let observed = self.fake.take();
        assert_eq!(observed["external"], 0, "{observed}");
        requests
    }

    fn calls(&self) -> Vec<String> {
        self.spoof
            .snapshot()
            .unwrap()
            .calls
            .into_iter()
            .map(|call| call.name)
            .collect()
    }

    fn codex_home(&self) -> std::path::PathBuf {
        self.root.join("home")
    }
}

/// The example config with the overlay home and the app server's home here.
fn config(root: &Path) -> BridgeConfig {
    let text = include_str!("../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    let home = root.join("overlay");
    std::fs::create_dir_all(&home).unwrap();
    config.home = Some(HomeConfig {
        dir: home,
        agent_tools: AgentTools::default(),
    });
    config.codex.home = Some(root.join("home"));
    config
}

/// Codex's login result for the spoof; any client request is declined.
async fn completion(io: &mut host::Io) -> bool {
    loop {
        match io.next_event().await.unwrap() {
            Message::Notification { method, params, .. } if method == "mcpServer/oauthLogin/completed" => {
                assert_eq!(params["name"], "spoof", "{params}");
                return params["success"].as_bool().unwrap_or(false);
            }
            Message::Request { id, .. } => {
                io.respond(&id, &json!({"decision":"decline"})).unwrap();
            }
            _ => (),
        }
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}
