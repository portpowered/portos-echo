//! The delivered bridge, a scripted runner and a loopback Wyoming speaker.
use super::{duplex::World, provider::Control};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{controlled, selectors},
};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::time::Instant;

pub(in crate::lab_run) const ID: &str = echo_lab_core::scenario_ids::AUDIO_CLIP_DUCKED;
const START: &str = "Play the test clip.";
const MARKER: &str = "Read the test marker.";
const ANSWER: &str = "The test marker.";
const CLIP_LEVEL: i16 = 1800;

struct ReplyStart {
    stream: usize,
    voiced_before: usize,
    signed_before: usize,
}

pub(in crate::lab_run) fn utterance(value: &str) -> Result<Step, String> {
    if matches!(value, START | MARKER) {
        Ok(Step::SayText(value.into()))
    } else {
        Err("audio clip: unexpected synthetic utterance".into())
    }
}

pub(in crate::lab_run) struct Clips<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    deadline: Instant,
    worlds: Option<(World, World)>,
    checked: bool,
}

impl<'a> Clips<'a> {
    pub(in crate::lab_run) fn new(options: &'a Options) -> Result<Self, String> {
        Ok(Self {
            options,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|_| "audio clip: runtime unavailable")?,
            deadline: Instant::now() + Duration::from_secs(120),
            worlds: None,
            checked: false,
        })
    }

    async fn step(
        options: &Options,
        worlds: &mut Option<(World, World)>,
        step: &Step,
        artifacts: &mut Artifacts,
    ) -> Result<(), String> {
        match step {
            Step::SayText(text) if text == START && worlds.is_none() => {
                *worlds = Some(tokio::try_join!(
                    start(options, &artifacts.root, "normal"),
                    start(options, &artifacts.root, "barge"),
                )?);
            }
            Step::SayText(text) if text == MARKER => {
                let (normal, barge) = worlds.as_mut().ok_or("audio clip: playback not prepared")?;
                tokio::try_join!(normal.marker(false), barge.marker(true))?;
            }
            Step::Trace(expected) => {
                let (normal, barge) = worlds.as_mut().ok_or("audio clip: playback not prepared")?;
                selectors::check(&normal.trace.records, &selectors::parse(expected)?, Some("run-1"))?;
                let normal = normal.clip_result(false)?;
                let barge = barge.clip_result(true)?;
                let (stops, refusal) = tokio::try_join!(
                    stop_case(options, &artifacts.root),
                    refusal_case(options, &artifacts.root),
                )?;
                for measurement in [normal, barge, stops, refusal] {
                    let event = measurement["event"]
                        .as_str()
                        .ok_or("audio clip: missing evidence event")?;
                    artifacts.event(event, None, Some(&measurement.to_string()))?;
                }
            }
            _ => return Err("audio clip: unexpected journey step".into()),
        }
        Ok(())
    }
}

impl Driver for Clips<'_> {
    fn execute(&mut self, step: &Step, _: usize, _: Option<&Step>, artifacts: &mut Artifacts) -> Result<(), String> {
        self.runtime.block_on(controlled(
            Self::step(self.options, &mut self.worlds, step, artifacts),
            self.options.cancel.as_deref(),
            self.deadline,
        ))?;
        self.checked |= matches!(step, Step::Trace(_));
        Ok(())
    }

    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String> {
        if let Some((normal, barge)) = self.worlds.take() {
            let (a, b) = self
                .runtime
                .block_on(async { tokio::join!(normal.close(), barge.close()) });
            a?;
            b?;
        }
        if !self.checked {
            return Err("audio clip: no completed journey".into());
        }
        artifacts.checks.insert("audio_clip_ducked".into(), true);
        Ok(())
    }
}

async fn start(options: &Options, root: &Path, case: &str) -> Result<World, String> {
    let script = json!([[{"call":"play_audio","arguments":{"path":"marker.wav"}},{"say":"Clip started."}]]);
    let mut world = open(options, root, case, &script).await?;
    world.delegate().await?;
    world
        .wait(
            "audible clip before the marker",
            |w| w.count("clip.started") == 1 && w.bed_frames() > 1,
            20,
        )
        .await?;
    world.clip_voice("Clip started.", false).await?;
    Ok(world)
}

async fn open(options: &Options, root: &Path, case: &str, script: &Value) -> Result<World, String> {
    let mut world = World::start_audio(options, root.join(format!("{case}.private")), script, configure, true).await?;
    world.satellite.speak(true).await?;
    world.connected().await?;
    Ok(world)
}

fn configure(root: &Path) -> Result<(), String> {
    let home = root.join("agent-home");
    let media = home.join("media");
    std::fs::create_dir_all(&media).map_err(|_| "audio clip: media fixture directory")?;
    let frames = 6 * 24_000_u32;
    let size = frames * 2;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&24_000_u32.to_le_bytes());
    wav.extend_from_slice(&48_000_u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend((0..frames).flat_map(|_| CLIP_LEVEL.to_le_bytes()));
    std::fs::write(media.join("marker.wav"), wav).map_err(|_| "audio clip: fixture write failed")?;
    let path = root.join("configured.private/bridge.toml");
    let text = std::fs::read_to_string(&path).map_err(|_| "audio clip: fixture configuration")?;
    std::fs::write(
        path,
        format!("{text}\n[home]\ndir = '{}'\nagent_tools = false\n", home.display()),
    )
    .map_err(|_| "audio clip: cannot configure media home".into())
}

impl World {
    async fn delegate(&mut self) -> Result<(), String> {
        self.provider.control(Control::Delegate(0)).await?;
        self.wait(
            "runner handback",
            |w| w.provider.count("appends") == 1 && w.count("delegation.resolved") == 1,
            0,
        )
        .await
    }

    async fn marker(&mut self, barge: bool) -> Result<(), String> {
        let bed_before = self.bed_frames();
        self.wait("idle clip between replies", |w| w.bed_frames() > bed_before, 20)
            .await?;
        let idle = self.active_stream().ok_or("audio clip: missing idle stream")?;
        self.satellite.speak(false).await?;
        self.transcript("audio-marker", "user", MARKER, true).await?;
        self.wait(
            "marker's Wyoming stream",
            |w| w.active_stream().is_some_and(|stream| stream > idle),
            0,
        )
        .await?;
        self.clip_voice(ANSWER, barge).await?;
        let forwarded = self.voiced_frames();
        self.wait("clip end", |w| w.count("clip.ended") == 1, 20).await?;
        if barge && self.voiced_frames() != forwarded {
            return Err("audio clip: stale reply PCM before the clip ended".into());
        }
        Ok(())
    }

    fn voiced_frames(&self) -> usize {
        self.clock["pcm"].as_array().map_or(0, Vec::len)
    }

    fn bed_frames(&self) -> usize {
        self.clock["clip_pcm"].as_array().map_or(0, |frames| {
            frames
                .iter()
                .filter(|row| row["pcm_bytes"] == 960 && row["nonzero_samples"] == 480)
                .count()
        })
    }

    fn active_stream(&self) -> Option<usize> {
        self.satellite.observed.borrow().active_stream()
    }

    fn signed_frames(&self, stream: usize) -> usize {
        self.satellite.observed.borrow().signed_frames(stream)
    }

    fn wire(&self) -> Value {
        self.satellite.observed.borrow().session_observation()
    }

    async fn first_voice(&mut self, text: &str) -> Result<ReplyStart, String> {
        let sent = self.provider.count("events_sent");
        self.transcript("audio-voice", "assistant", text, false).await?;
        // The sideband and RTP arrive independently. Hold simulated time while
        // the provider sends the delta and the bridge opens its Wyoming stream.
        self.wait(
            "provider delta and Wyoming start",
            |w| w.provider.count("events_sent") > sent && w.active_stream().is_some(),
            0,
        )
        .await?;
        let stream = self.active_stream().ok_or("audio clip: missing reply stream")?;
        let before = ReplyStart {
            stream,
            voiced_before: self.voiced_frames(),
            signed_before: self.signed_frames(stream),
        };
        self.provider.control(Control::Audio(0..5)).await?;
        self.wait_for_voice("forwarded reply PCM", &before, 3).await?;
        Ok(before)
    }

    async fn wait_for_voice(&mut self, phase: &str, before: &ReplyStart, frames: usize) -> Result<(), String> {
        // A fresh stream has a full playout lead. A second utterance in the
        // same reply needs paced steps to release frames beyond that lead.
        let step = if before.signed_before == 0 { 0 } else { 20 };
        self.wait(
            phase,
            |w| {
                w.voiced_frames() >= before.voiced_before + frames
                    && w.signed_frames(before.stream) >= before.signed_before + frames
            },
            step,
        )
        .await
        .map_err(|error| {
            let voiced = self.voiced_frames() - before.voiced_before;
            let signed = self.signed_frames(before.stream) - before.signed_before;
            format!(
                "{error}; stream={} clock_frames={voiced} wire_frames={signed} required={frames}",
                before.stream
            )
        })
    }

    async fn finish_voice(&mut self, text: &str, before: &ReplyStart) -> Result<(), String> {
        let played = self.count("reply.played");
        self.finish_utterance(text, before).await?;
        self.wait(
            "reply Played",
            |w| w.count("reply.played") == played + 1 && wire_ended(&w.wire(), before.stream, "stop"),
            20,
        )
        .await
    }

    async fn finish_utterance(&mut self, text: &str, before: &ReplyStart) -> Result<(), String> {
        self.provider.control(Control::Audio(5..11)).await?;
        self.wait_for_voice("reply tail on Wyoming", before, 9).await?;
        let sent = self.provider.count("events_sent");
        self.transcript("audio-done", "assistant", text, true).await?;
        self.wait("provider done", |w| w.provider.count("events_sent") > sent, 0)
            .await
    }

    async fn clip_voice(&mut self, text: &str, barge: bool) -> Result<(), String> {
        let before = self.first_voice(text).await?;
        if !barge {
            return self.finish_voice(text, &before).await;
        }
        let played = self.count("reply.played");
        let voiced_at_barge = self.voiced_frames();
        self.satellite.speak(false).await?;
        self.provider
            .control(Control::Events(
                "audio-barge",
                vec![
                    json!({"type":"input_audio_buffer.speech_started"}),
                    json!({"type":"input_transcript.added","item":{"text":"Stop speaking."}}),
                ],
            ))
            .await?;
        self.wait(
            "marker flush and Played receipt",
            |w| w.count("reply.played") == played + 1 && wire_ended(&w.wire(), before.stream, "flush"),
            20,
        )
        .await?;
        let forwarded_at_cut = self.voiced_frames();
        let bed_at_cut = self.bed_frames();
        self.wait(
            "clip PCM after marker flush",
            |w| {
                w.count("clip.ended") == 1
                    || (w.bed_frames() > bed_at_cut && wire_has_clip_after(&w.wire(), before.stream))
            },
            20,
        )
        .await?;
        if self.count("clip.ended") != 0
            || self.voiced_frames() != forwarded_at_cut
            || forwarded_at_cut > voiced_at_barge + 2
        {
            return Err("audio clip: expected continuing clip PCM without stale reply after flush".into());
        }
        Ok(())
    }

    fn results(&self) -> Result<Vec<Value>, String> {
        let state = self.provider.observed.borrow();
        state["models"]
            .as_array()
            .and_then(|models| models.last())
            .and_then(|model| model["outputs"].as_array())
            .ok_or("audio clip: missing runner results")?
            .iter()
            .map(|value| {
                serde_json::from_str(value.as_str().ok_or("audio clip: malformed runner output")?)
                    .map_err(|_| "audio clip: malformed result JSON".into())
            })
            .collect()
    }

    fn clip_result(&self, barge: bool) -> Result<Value, String> {
        let results = self.results()?;
        let [result] = results.as_slice() else {
            return Err("audio clip: expected one play receipt".into());
        };
        let id = result["clip_id"].as_str().ok_or("audio clip: missing returned ID")?;
        let rows = &self.trace.records;
        let start = position(rows, |row| row["event"] == "clip.started" && row["clip_id"] == id)?;
        let end = position(rows, |row| {
            row["event"] == "clip.ended" && row["clip_id"] == id && row["by"] == "end"
        })?;
        let outcome = if barge { "cut" } else { "played" };
        let (reply, quality) = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row["event"] == "reply.played")
            .nth(1)
            .and_then(|(i, row)| (row["outcome"] == outcome).then(|| (i, rows.get(i + 1))))
            .ok_or("audio clip: marker reply outcome differs")?;
        let ducked = quality
            .filter(|row| row["event"] == "reply.quality")
            .and_then(|row| row["ducked_frames"].as_u64())
            .ok_or("audio clip: missing ducked frames")?;
        let wire = self.wire();
        if !(start < reply && reply < end && ducked > 0 && self.bed_frames() > 0) {
            return Err("audio clip: start, ducked reply and end are out of order".into());
        }
        Ok(
            json!({"event":if barge {"reply.cut"} else {"audio.clip.played"},"clip_id":id,
            "start_row":start,"reply_row":reply,"end_row":end,"ducked_frames":ducked,
            "clip_pcm_frames":self.bed_frames(),"wire":wire}),
        )
    }
}

fn wire_ended(wire: &Value, stream: usize, ending: &str) -> bool {
    let row = &wire["streams"][stream];
    row["ending"] == ending
        && row["stopped_us"]
            .as_u64()
            .zip(row["played_us"].as_u64())
            .is_some_and(|(stop, ack)| stop <= ack)
}

fn wire_has_clip_after(wire: &Value, stream: usize) -> bool {
    wire["streams"].as_array().is_some_and(|streams| {
        streams.iter().skip(stream + 1).any(|row| {
            row["pcm_bytes"].as_u64().is_some_and(|bytes| bytes >= 960)
                && row["minimum"].as_i64().is_some_and(|minimum| minimum > 0)
                && row["maximum"]
                    .as_i64()
                    .is_some_and(|maximum| maximum <= i64::from(CLIP_LEVEL))
        })
    })
}

fn position(rows: &[Value], test: impl Fn(&Value) -> bool) -> Result<usize, String> {
    rows.iter()
        .position(test)
        .ok_or_else(|| "audio clip: missing lifecycle row".into())
}

async fn stop_case(options: &Options, root: &Path) -> Result<Value, String> {
    let script = json!([[
        {"call":"play_audio","arguments":{"path":"marker.wav","loop":true}},
        {"call":"play_audio","arguments":{"path":"echo-alarm.wav","loop":true}},
        {"call":"stop_audio","arguments":{},"clip_from":1,"wait_for_release":true},
        {"call":"stop_audio","arguments":{},"wait_for_release":true},
        {"say":"Clips stopped."}
    ]]);
    let mut world = open(options, root, "stop", &script).await?;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait(
            "two clip starts",
            |w| w.count("clip.started") == 2 && w.provider.count("waiting") == 1,
            20,
        )
        .await?;
    world.provider.control(Control::ReleaseGoodbye).await?;
    world
        .wait(
            "targeted stop",
            |w| w.count("clip.ended") == 1 && w.provider.count("waiting") == 2,
            20,
        )
        .await?;
    let after_target = world.bed_frames();
    world
        .wait("remaining clip PCM", |w| w.bed_frames() > after_target, 20)
        .await?;
    let filler = "One moment.";
    let first = world.first_voice(filler).await?;
    world.provider.control(Control::ReleaseGoodbye).await?;
    world
        .wait(
            "all-stop handback",
            |w| w.count("clip.ended") == 2 && w.provider.count("appends") == 1,
            20,
        )
        .await?;
    // The in-flight runner's answer follows its filler within the same
    // reply. Finish both voiced utterances before expecting Played.
    world.finish_utterance(filler, &first).await?;
    world.clip_voice("Clips stopped.", false).await?;
    let evidence = stopped_receipts(&world, after_target)?;
    world.close().await?;
    Ok(evidence)
}

fn stopped_receipts(world: &World, after_target: usize) -> Result<Value, String> {
    let results = world.results()?;
    let [clip, alarm, target_stop, all_stop] = results.as_slice() else {
        return Err("audio clip: expected four stop journey receipts".into());
    };
    let rows = world
        .trace
        .records
        .iter()
        .filter(|row| row["event"] == "clip.ended")
        .collect::<Vec<_>>();
    if rows.len() != 2
        || rows[0]["clip_id"] != alarm["clip_id"]
        || rows[1]["clip_id"] != clip["clip_id"]
        || rows.iter().any(|row| row["by"] != "stop")
        || target_stop != &json!({})
        || all_stop != &json!({})
    {
        return Err("audio clip: stop receipts or clip IDs differ".into());
    }
    Ok(
        json!({"event":"audio.clip.stopped","targeted":rows[0]["clip_id"],"all":rows[1]["clip_id"],
        "pcm_after_targeted_stop":world.bed_frames() - after_target,"reply_played":world.count("reply.played")}),
    )
}

async fn refusal_case(options: &Options, root: &Path) -> Result<Value, String> {
    let script = json!([[{"call":"play_audio","arguments":{"path":"../outside.wav"}},{"say":"Clip refused."}]]);
    let mut world = open(options, root, "refusal", &script).await?;
    world.delegate().await?;
    world.clip_voice("Clip refused.", false).await?;
    if world.results()? != [json!({"error":"invalid_arguments"})]
        || world.count("clip.started") != 0
        || world.bed_frames() != 0
    {
        return Err("audio clip: escaping path was not safely refused".into());
    }
    world.close().await?;
    Ok(json!({"event":"audio.clip.refused","error":"invalid_arguments","starts":0,"bed_frames":0,"reply_played":1}))
}
