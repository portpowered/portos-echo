//! A paired screen's real authorized Settings HTTP over loopback, served by a bridge settings host
//! on a temp home: the screen side of the prompt admission tests.
use crate::bridge_settings::SettingsHost;
use echo_config::{BridgeConfig, SettingsOverlay};
use echo_contracts::secret::Secret;
use echo_screen_contract::settings_v1::{LinkStatusV1, PromptTextsV1, SettingsSnapshotV1};
use echo_screen_server::{ScreenServer, serve_with_settings, settings_channel};
use reqwest::{Client, StatusCode};
use std::{path::PathBuf, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};

const TOKEN: &str = "synthetic-settings-pair";
const BASE: &str = "[echo]\nhost='127.0.0.1'\n[live]\nvoice='cove'\ncredential_file='absent/live'\n[agent]\n[mcp]\n[screen]\npairing_token_file='absent/pairing'\n[audit]\nlog_dir='absent/logs'\n";

pub(super) struct Fixture {
    root: tempfile::TempDir,
    server: ScreenServer,
    _states: mpsc::Sender<echo_screen_contract::UiState>,
    host: JoinHandle<()>,
    client: Client,
}

impl Fixture {
    pub(super) async fn open() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("bridge.toml"), BASE).unwrap();
        let mut base = BridgeConfig::from_toml_str(BASE).unwrap();
        base.home = Some(echo_config::HomeConfig {
            dir: root.path().join("home"),
            agent_tools: echo_config::AgentTools::default(),
        });
        let prompts = PromptTextsV1 {
            voice: echo_config::LIVE_INSTRUCTIONS.into(),
            runner: echo_config::RUNNER_INSTRUCTIONS.into(),
        };
        let mut owner = SettingsHost::open(base, SettingsOverlay::default(), prompts, vec![]).unwrap();
        let (send, mut inbox) = settings_channel();
        let (states, input) = mpsc::channel(32);
        let server = serve_with_settings(
            "127.0.0.1:0".parse().unwrap(),
            Secret::new(TOKEN.into()),
            input,
            Some(send),
        )
        .await
        .unwrap();
        let host = tokio::spawn(async move {
            while let Some(request) = inbox.recv().await {
                request
                    .commit(|operation| owner.transaction(operation, LinkStatusV1::Unconfigured))
                    .await;
            }
        });
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        Self {
            root,
            server,
            _states: states,
            host,
            client,
        }
    }

    pub(super) fn url(&self, route: &str) -> String {
        let mut url = reqwest::Url::parse("http://127.0.0.1").unwrap();
        url.set_port(Some(self.server.bound_addr.port())).unwrap();
        url.set_path(route);
        url.set_query(Some(&format!("token={TOKEN}")));
        url.into()
    }

    pub(super) fn path(&self, file: &str) -> PathBuf {
        self.root.path().join("home").join(file)
    }

    pub(super) async fn snapshot(&self) -> SettingsSnapshotV1 {
        let response = self.client.get(self.url("/settings/v1")).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response.json().await.unwrap()
    }

    pub(super) async fn close(mut self) {
        self.server.shutdown().await.unwrap();
        self.host.await.unwrap();
    }
}
