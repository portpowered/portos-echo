//! Opt-in configured device journey. Legacy B0 stays in `run_device`.
pub mod config;
mod confirmation;
mod generation;
mod observations;
pub(crate) mod onboard;
pub mod pcm;
mod recovery;
mod runtime;
use runtime::wire;

use super::{Driver, Step, run_device::Device, run_options::Options, run_report::Artifacts};

pub struct Configured<'a> {
    options: &'a Options,
    errors: &'a mut dyn std::io::Write,
    presses: u64,
    bench: Device<'a>,
    executor: tokio::runtime::Runtime,
    state: runtime::Runtime,
    config: String,
    iteration: u64,
    wire_endpoint: Option<std::net::SocketAddr>,
    wire: Option<wire::Observer>,
    wire_replies: usize,
    session: bool,
    /// How long one reply, screen or trace observation may wait.
    window: std::time::Duration,
}

impl<'a> Configured<'a> {
    /// # Errors
    /// Returns the failure as text, such as an unmet device prerequisite.
    pub fn new(options: &'a Options, config: String, errors: &'a mut dyn std::io::Write) -> Result<Self, String> {
        let mut state = runtime::Runtime::default();
        let wire_endpoint = if let Some(launcher) = &options.on_device {
            onboard::admit(options)?;
            let shell = Box::new(onboard::Adb::new(&options.adb));
            state.remote = Some(onboard::Remote::new(launcher.clone(), shell));
            None
        } else {
            wire::endpoint(options, &config)?
        };
        let session = runtime::session::selected(options)?;
        let window = runtime::observation(&config)?;
        state.clip = options.wake_clip.as_ref().map(|clip| clip.metadata.clone());
        state.configure_portos_options(options, &config)?;
        if config::setup::requested(options)? {
            let parsed =
                echo_config::BridgeConfig::from_toml_str(&config).map_err(|_| "device: invalid setup configuration")?;
            state.spoof_port = Some(config::setup::port(&parsed)?);
        }
        Ok(Self {
            options,
            errors,
            presses: 0,
            iteration: 0,
            bench: Device::new(options),
            executor: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "device: cannot start runtime")?,
            state,
            config,
            wire_endpoint,
            wire: None,
            wire_replies: 0,
            session,
            window,
        })
    }

    fn start(&mut self, artifacts: &Artifacts) -> Result<(), String> {
        self.bench.firmware()?;
        if !self.state.started {
            if let Some(address) = self.wire_endpoint {
                self.wire = Some(wire::Observer::start(self.options, address)?);
                let _entered = self.executor.enter();
                self.wire.as_mut().ok_or("device: missing wire owner")?.launch()?;
            }
            let result = self.executor.block_on(runtime::controlled(
                self.state.start(
                    self.options.bridge.as_deref(),
                    &self.config,
                    &artifacts.root,
                    self.options
                        .bridge_config
                        .as_deref()
                        .map(|path| config::voice::collect(self.options).map(|settings| (path, !settings.is_empty())))
                        .transpose()?,
                ),
                self.options.cancel.as_deref(),
            ));
            // M5 must never publish partial link counts after failed startup.
            // Other journeys still collect their trace after a screen fault.
            self.state.invalid |= result.is_err() && self.state.portos.is_some();
            self.state.startup_result(result)?;
        }
        Ok(())
    }

    fn press_mute(&mut self, index: usize, artifacts: &mut Artifacts) -> Result<(), String> {
        self.state.arm_mute()?;
        let elapsed = confirmation::wait(
            self.options.operator_confirm.as_deref(),
            self.options.cancel.as_deref(),
            self.errors,
        )?;
        self.presses += 1;
        self.state.confirmed(index, self.presses, elapsed, artifacts)?;
        let expected = if self.presses % 2 == 1 {
            serde_json::json!({"state":"muted"})
        } else {
            serde_json::json!({"state":"ready","message":"Echo Live ready"})
        };
        self.executor.block_on(runtime::observed(
            self.state.ui(&expected, index, artifacts),
            self.options.cancel.as_deref(),
            self.window,
        ))
    }
}

impl Driver for Configured<'_> {
    fn execute(
        &mut self,
        step: &Step,
        index: usize,
        next: Option<&Step>,
        artifacts: &mut Artifacts,
    ) -> Result<(), String> {
        self.start(artifacts)?;
        match step {
            Step::Mcp(action) => self.mcp(*action, index, artifacts),
            Step::Restart { process, count, say } => self.restart(process, *count, say, index, artifacts),
            Step::Press(key) if key == "mute" => self.press_mute(index, artifacts),
            Step::Ui(value) => self.executor.block_on(runtime::observed(
                self.state.ui(value, index, artifacts),
                self.options.cancel.as_deref(),
                self.window,
            )),
            Step::Trace(values) => self.executor.block_on(runtime::observed(
                async {
                    if self.session
                        && values
                            .iter()
                            .any(|v| v.as_str().is_some_and(|v| v == "wyoming.run_ended"))
                    {
                        self.state.finish_session(index).await?;
                    }
                    self.state.trace_step(values, index).await
                },
                self.options.cancel.as_deref(),
                self.window,
            )),
            Step::SayFile(path) => self.play(path, index, next, artifacts),
            Step::SayText(text) => self.play_text(text, index, next, artifacts),
            _ => self.bench.execute(step, index, next, artifacts),
        }
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        let bench = super::combine(self.bench.close(artifacts), self.trace_budget(artifacts));
        let root = artifacts.root.clone();
        let owned = self.executor.block_on(self.state.close(&root, artifacts));
        let wire = match self.wire.as_mut() {
            Some(wire) => self.executor.block_on(wire.close(artifacts)),
            None => Ok(()),
        };
        self.wire.take();
        let result = super::combine(super::combine(bench, owned), wire);
        if result.is_err() {
            self.state.invalid = true;
            artifacts.link_counts = None;
        }
        result
    }
}

/// Parses one non-`say` step for a device run.
///
/// # Errors
/// Returns the failure as text when the step is unsupported.
pub fn step(value: &serde_json::Value, scenario: &str, options: &Options) -> Result<Step, String> {
    if value["expect_screen"]["sequence"].is_array() {
        return Ok(Step::Ui(value["expect_screen"].clone()));
    }
    if options.wake_clip.is_some() && value.get("restart").is_some() {
        let restart = &value["restart"];
        let process = restart["process"].as_str().ok_or("device: unsupported restart")?;
        let count = restart["count"].as_u64().ok_or("device: unsupported restart")?;
        if !matches!(process, "bridge" | "hassmic-host") || !(1..=10).contains(&count) {
            return Err("device: unsupported restart".into());
        }
        return Ok(Step::Restart {
            process: process.into(),
            count,
            say: std::path::PathBuf::new(),
        });
    }
    if value["expect_screen"].get("state").is_some()
        || value.get("expect_trace").is_some()
        || value.get("press").is_some()
        || value.get("restart").is_some()
    {
        return super::sim::parse_step(value, scenario);
    }
    super::run_oracles::parse(value)
}
