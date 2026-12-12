//! Shared duplex fixture for Live-originated replies on the pinned app server.
mod satellite;

use super::provider::{Control, Provider};
use crate::lab_run::{
    run_options::Options,
    sim::{
        m2::codex::{collect_run_playout, config::Root},
        process::Process,
        production::{self, Screen},
        trace::Trace,
    },
};
pub(super) use satellite::Satellite;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::time::Instant;

pub(super) struct World {
    bridge: Process,
    pub(super) satellite: Satellite,
    pub(super) provider: Provider,
    screen: Screen,
    root: Root,
    allow_ready: bool,
    pub(super) clock: Value,
    pub(super) trace: Trace,
    pub(super) run_id: &'static str,
}

impl World {
    pub async fn start(
        options: &Options,
        output: PathBuf,
        script: &Value,
        configure: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<Self, String> {
        Self::start_audio(options, output, script, configure, false).await
    }

    pub async fn start_audio(
        options: &Options,
        output: PathBuf,
        script: &Value,
        configure: impl FnOnce(&Path) -> Result<(), String>,
        idle_audio: bool,
    ) -> Result<Self, String> {
        Self::start_configured(options, output, script, configure, idle_audio, None).await
    }

    pub(super) async fn start_configured(
        options: &Options,
        output: PathBuf,
        script: &Value,
        configure: impl FnOnce(&Path) -> Result<(), String>,
        idle_audio: bool,
        settings_epoch: Option<u64>,
    ) -> Result<Self, String> {
        let root = Root::create(output)?;
        Self::start_at(options, root, script, configure, idle_audio, settings_epoch).await
    }

    async fn start_at(
        options: &Options,
        root: Root,
        script: &Value,
        configure: impl FnOnce(&Path) -> Result<(), String>,
        idle_audio: bool,
        settings_epoch: Option<u64>,
    ) -> Result<Self, String> {
        let bridge = options
            .bridge
            .as_deref()
            .filter(|path| production::selected(path))
            .ok_or("duplex: requires the prebuilt production bridge")?;
        let satellite = Satellite::open(idle_audio).await?;
        let provider = Provider::start(&options.python, script).await?;
        let mut command = tokio::process::Command::new(bridge);
        crate::lab_run::sim::m3::configure(&mut command, &root.0, satellite.address.port(), &provider.origin)?;
        configure(&root.0)?;
        if let Some(photo) = script.get("photo_edit") {
            super::photo_edit::configure(&root.0, &provider.origin, photo)?;
        }
        if let Some(epoch) = settings_epoch {
            command.args(["--sim-epoch", &epoch.to_string()]);
        }
        let mut bridge = Process::start_bridge(&mut command, false)?;
        bridge.expect("bridge.ready").await?;
        let trace = read_trace(&root.0)?;
        let screen_address = trace
            .records
            .iter()
            .find(|row| row["event"] == "screen.listening")
            .and_then(|row| row["address"].as_str())
            .ok_or("duplex: missing paired screen")?
            .parse()
            .map_err(|_| "duplex: invalid screen address")?;
        // A Settings generation can publish link state before the ready event.
        let screen = Screen::connect(screen_address, settings_epoch.is_none()).await?;
        Ok(Self {
            bridge,
            satellite,
            provider,
            screen,
            root,
            allow_ready: settings_epoch.is_some(),
            clock: Value::Null,
            trace,
            run_id: "run-1",
        })
    }

    pub async fn connected(&mut self) -> Result<(), String> {
        self.wait(
            "Live connection",
            |world| {
                world.clock["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|row| row["state"]["state"] == "connected"))
            },
            20,
        )
        .await
    }

    pub async fn start_pcm(&mut self, index: usize) -> Result<usize, String> {
        let start_bytes = self.satellite.observed.borrow().played;
        // Control and RTP travel independently. Wait for the device's
        // audio-start before sending the finite audio burst.
        self.wait(
            "Wyoming reply start",
            |world| world.satellite.observed.borrow().reply_frames().len() == index + 1,
            0,
        )
        .await?;
        self.provider.control(Control::Audio(0..5)).await?;
        self.wait(
            "first reply PCM",
            |world| world.satellite.observed.borrow().played >= start_bytes + 2_880,
            0,
        )
        .await?;
        Ok(start_bytes)
    }

    pub async fn tail_pcm(&mut self, start_bytes: usize) -> Result<(), String> {
        self.provider.control(Control::Audio(5..11)).await?;
        self.wait(
            "reply PCM tail",
            |world| world.satellite.observed.borrow().played >= start_bytes + 8_640,
            0,
        )
        .await
    }

    pub async fn played(&mut self, index: usize, text: &str) -> Result<(), String> {
        let played = self.count("reply.played");
        self.transcript("reply-done", "assistant", text, true).await?;
        self.wait(
            "device and bridge Played",
            |world| {
                world.count("reply.played") == played + 1
                    && world.satellite.observed.borrow().replies_played() == index + 1
            },
            20,
        )
        .await
    }

    pub async fn transcript(&self, tag: &'static str, role: &str, text: &str, done: bool) -> Result<(), String> {
        let kind = if role == "user" {
            "input_transcript.added"
        } else {
            "output_transcript.added"
        };
        let event = if done {
            json!({"type":"turn.done","turn":{"role":role,"transcript":text}})
        } else {
            json!({"type":kind,"item":{"text":text}})
        };
        self.provider.control(Control::Events(tag, vec![event])).await
    }

    pub fn count(&self, event: &str) -> usize {
        self.trace
            .records
            .iter()
            .filter(|row| row["run_id"] == self.run_id && row["event"] == event)
            .count()
    }

    pub(super) async fn presence_camera(&mut self, input: &str) -> Result<(), String> {
        self.bridge
            .send(&json!({"action":"presence_camera_fixture","input":input}))
            .await?;
        presence_camera_receipt(input, self.run_id, self.allow_ready, async || self.bridge.line().await).await
    }

    pub fn epoch(&self) -> u64 {
        self.clock["epoch_ms"].as_u64().unwrap_or(0)
    }

    pub async fn ready(&mut self) -> Result<(), String> {
        self.screen.expect(&json!({"state":"speaking"})).await?;
        self.screen.next().await?;
        self.screen
            .expect(&json!({"state":"ready","message":"Echo Live ready"}))
            .await
    }

    pub async fn step(&mut self, milliseconds: u64) -> Result<(), String> {
        // Silent RTP only fills a gap between replies: inside one, the stepped
        // bridge clock would take it for late reply audio.
        let open = {
            let observed = self.satellite.observed.borrow();
            observed.reply_frames().len() > observed.replies_played()
        };
        if !open {
            self.provider.advance(milliseconds);
        }
        let result = collect_run_playout(
            &mut self.bridge,
            &mut self.clock,
            milliseconds,
            self.run_id,
            self.allow_ready,
        )
        .await;
        self.refresh_trace()?;
        result.map(|_| ()).map_err(|error| {
            let recent: Vec<_> = self
                .trace
                .records
                .iter()
                .rev()
                .take(8)
                .map(|row| &row["event"])
                .collect();
            format!("{error}; recent bridge events={recent:?}")
        })
    }

    pub(super) fn refresh_trace(&mut self) -> Result<(), String> {
        self.trace = read_trace(&self.root.0)?;
        Ok(())
    }

    /// Step until `done`. The phase's own timing is the stepped clock's; the wall-clock bound is
    /// only the stage liveness guard that names a phase whose processes stopped making progress.
    pub async fn wait(&mut self, phase: &str, done: impl Fn(&Self) -> bool, milliseconds: u64) -> Result<(), String> {
        let expires = Instant::now() + crate::lab_run::sim::STAGE_LIVENESS;
        while !done(self) {
            if Instant::now() >= expires {
                let events: Vec<_> = self.trace.records.iter().map(|row| &row["event"]).collect();
                return Err(format!("duplex: {phase} stalled; trace events={events:?}"));
            }
            self.provider
                .tick()
                .await
                .map_err(|error| format!("duplex: {phase}: {error}"))?;
            self.step(milliseconds).await?;
        }
        Ok(())
    }

    pub async fn close(self) -> Result<(Value, Trace), String> {
        self.into_stopped().await.map(|(snapshot, trace, _)| (snapshot, trace))
    }

    pub(super) async fn restart(
        self,
        options: &Options,
        script: &Value,
        configure: impl FnOnce(&Path) -> Result<(), String>,
        epoch: u64,
    ) -> Result<(Self, Value, Trace), String> {
        let (snapshot, trace, root) = self.into_stopped().await?;
        std::fs::remove_file(root.0.join("bridge.private.jsonl")).map_err(|_| "duplex: cannot reset trace")?;
        let world = Self::start_at(options, root, script, configure, true, Some(epoch)).await?;
        Ok((world, snapshot, trace))
    }

    async fn into_stopped(self) -> Result<(Value, Trace, Root), String> {
        let Self {
            mut bridge,
            mut satellite,
            provider,
            root,
            screen,
            ..
        } = self;
        let quiet = provider.quiesce().await;
        let bridge = bridge.close().await;
        drop(screen);
        let satellite = satellite.close().await;
        let provider = provider.close().await;
        let snapshot = bridge.and(satellite).and(provider)?;
        quiet?;
        let trace = read_trace(&root.0)?;
        Ok((snapshot, trace, root))
    }
}

async fn presence_camera_receipt(
    input: &str,
    run_id: &str,
    allow_ready: bool,
    mut next: impl AsyncFnMut() -> Result<Value, String>,
) -> Result<(), String> {
    const RECEIPT: &str = "bridge.presence_camera_fixture";
    // Lifecycle records can arrive between the camera command and its receipt.
    loop {
        let row = next().await?;
        match row["event"].as_str() {
            Some(RECEIPT) if row["input"] == input => return Ok(()),
            Some(RECEIPT) => return Err(format!("duplex: {RECEIPT} input mismatch for {input:?}")),
            Some("bridge.run_completed") if row["run_id"] == run_id => (),
            Some("bridge.ready") if allow_ready => (),
            event => {
                let received = event.unwrap_or("<missing event name>");
                return Err(format!("duplex: expected {RECEIPT}, received {received}"));
            }
        }
    }
}

fn read_trace(root: &Path) -> Result<Trace, String> {
    let bytes = std::fs::read(root.join("bridge.private.jsonl")).map_err(|_| "duplex: missing bridge trace")?;
    let mut trace = Trace::default();
    trace.append(&bytes)?;
    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn presence_camera_receipt_reads_past_lifecycle_events() {
        let next_clock = json!({"event":"bridge.clock_advanced","milliseconds":500});
        let mut rows = [
            json!({"event":"bridge.run_completed","run_id":"run-1"}),
            json!({"event":"bridge.ready"}),
            json!({"event":"bridge.presence_camera_fixture","input":"flat"}),
            next_clock.clone(),
        ]
        .into_iter();
        assert_eq!(
            presence_camera_receipt("flat", "run-1", true, async || rows.next().ok_or("EOF".into())).await,
            Ok(())
        );
        assert_eq!(rows.next(), Some(next_clock));
    }

    #[tokio::test]
    async fn presence_camera_receipt_rejects_unexpected_observations() {
        for (row, expected) in [
            (
                json!({"event":"bridge.run_completed","run_id":"run-2"}),
                "duplex: expected bridge.presence_camera_fixture, received bridge.run_completed",
            ),
            (
                json!({"event":"bridge.ready"}),
                "duplex: expected bridge.presence_camera_fixture, received bridge.ready",
            ),
            (
                json!({"event":"bridge.clock_advanced","milliseconds":500}),
                "duplex: expected bridge.presence_camera_fixture, received bridge.clock_advanced",
            ),
            (
                json!({"event":"bridge.presence_camera_fixture","input":"shifted"}),
                "duplex: bridge.presence_camera_fixture input mismatch for \"flat\"",
            ),
        ] {
            let mut row = Some(row);
            assert_eq!(
                presence_camera_receipt("flat", "run-1", false, async || row.take().ok_or("EOF".into())).await,
                Err(expected.into())
            );
        }
    }
}
