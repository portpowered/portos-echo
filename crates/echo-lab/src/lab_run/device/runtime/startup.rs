//! Select the production child only after explicit CLI admission.
use super::super::super::sim::{process::Process, production::Screen};
use super::{Runtime, Startup};
use std::path::Path;

impl Runtime {
    /// Start the nominated bridge with real Live. `real` names the nominated
    /// configuration and whether a voice overlay of it is staged instead.
    #[allow(clippy::disallowed_methods, reason = "Existing host time")]
    pub async fn start(
        &mut self,
        bridge: Option<&Path>,
        config: &str,
        root: &Path,
        real: Option<(&Path, bool)>,
    ) -> Result<(), String> {
        self.startup = Some(Startup::new("config_stage"));
        self.started = true;
        self.began = Some(std::time::Instant::now());
        self.trace_path = root.join("bridge.private.jsonl");
        self.start_spoof().await?;
        if self.remote.is_some() {
            self.stage_remote(config, root)?;
            self.generation = 1;
            self.phase("bridge_spawn")?;
            return self.launch_remote().await;
        }
        let (path, overlay) = real.ok_or("device: missing bridge configuration")?;
        self.real_config = Some(if overlay {
            root.join("configured.private/bridge.toml")
        } else {
            path.to_owned()
        });
        std::fs::create_dir(root.join("configured.private"))
            .map_err(|_| "device: cannot create private configuration")?;
        if overlay {
            super::super::config::write_private(&root.join("configured.private/bridge.toml"), config)?;
        }
        self.generation = 1;
        self.phase("bridge_spawn")?;
        self.launch(bridge.ok_or("device: missing bridge")?).await
    }

    pub(in crate::lab_run::device) async fn launch(&mut self, bridge: &Path) -> Result<(), String> {
        let mut command = self.command(bridge)?;
        self.bridge = Some(Process::start(&mut command)?);
        self.phase("bridge_ready")?;
        self.child()?.expect("bridge.ready").await?;
        self.phase("wyoming_connect")?;
        self.observe()?;
        if !self.trace.records.iter().any(|r| r["event"] == "wyoming.connected") {
            return Err("device: ready without fresh Wyoming connection".into());
        }
        self.phase("screen_endpoint")?;
        let address = self.screen_address()?;
        self.screen = Some(Screen::connect(address, true).await?);
        self.startup.as_ref().ok_or("device: missing startup")?.check()
    }

    pub(in crate::lab_run::device) fn screen_address(&self) -> Result<std::net::SocketAddr, String> {
        let address = self
            .trace
            .records
            .iter()
            .find(|r| r["event"] == "screen.listening")
            .and_then(|r| r["address"].as_str())
            .ok_or("device: missing screen endpoint")?
            .parse::<std::net::SocketAddr>()
            .map_err(|_| "device: invalid screen endpoint")?;
        if address.ip() != std::net::Ipv4Addr::LOCALHOST || address.port() == 0 {
            return Err("device: screen endpoint must be loopback".into());
        }
        Ok(address)
    }

    fn command(&self, bridge: &Path) -> Result<tokio::process::Command, String> {
        let mut command = tokio::process::Command::new(bridge);
        // The real child never inherits echo-lab's own fixture or sim overrides.
        for name in [
            "ECHO_LAB_WYOMING_ADDR",
            "ECHO_LAB_LIVE_URL",
            "ECHO_LAB_TRACE_PATH",
            "ECHO_LAB_SESSION_IDLE_SECONDS",
            "ECHO_LAB_UI_STATE_PATH",
            "ECHO_LAB_MCP_URL",
        ] {
            command.env_remove(name);
        }
        let path = self
            .real_config
            .as_ref()
            .ok_or("device: missing bridge configuration")?;
        command
            .arg("--config")
            .arg(path)
            .args(["--health-listen", "127.0.0.1:0"])
            .arg("--trace")
            .arg(&self.trace_path);
        Ok(command)
    }
}
