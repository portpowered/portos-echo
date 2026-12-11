use super::{duplex::World, in_session, oracle, provider::Control, wake};
use crate::lab_run::{
    Driver, Step,
    run_options::Options,
    run_report::Artifacts,
    sim::{selectors, trace::Trace},
};
use serde_json::{Value, json};

pub const ID: &str = "wake-presence-back";
const LABEL: &str = "Return";
const PROMPT: &str = "Tell me I am back.";
const OPENING: &str = "I will let you know when you return.";
const REPLY: &str = "You are back.";
const PARK_MS: u64 = 40_000;
const PERIOD_MS: u64 = 500;

pub struct PresenceWatch<'a> {
    options: &'a Options,
    runtime: tokio::runtime::Runtime,
    trace: Option<Trace>,
}

impl<'a> PresenceWatch<'a> {
    pub fn new(options: &'a Options) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| "presence: runtime unavailable")?;
        Ok(Self {
            options,
            runtime,
            trace: None,
        })
    }
}

impl Driver for PresenceWatch<'_> {
    fn execute(
        &mut self,
        step: &Step,
        index: usize,
        _: Option<&Step>,
        artifacts: &mut Artifacts,
    ) -> Result<(), String> {
        match step {
            Step::Press(key) if key == "wake" && self.trace.is_none() => {
                self.trace = Some(self.runtime.block_on(journey(self.options, artifacts))?);
                Ok(())
            }
            Step::Trace(values) => {
                let trace = self.trace.as_ref().ok_or("presence: missing completed run")?;
                selectors::check(
                    &trace.records,
                    &selectors::parse(values)?,
                    Some(if index == 1 { "run-1" } else { "run-2" }),
                )
            }
            _ => Err("presence: expected wake followed by trace checks".into()),
        }
    }

    fn close(&mut self, _: &mut Artifacts) -> Result<(), String> {
        Ok(())
    }
}

async fn journey(options: &Options, artifacts: &mut Artifacts) -> Result<Trace, String> {
    let script = json!({"realtime_loop":true,"turns":[[
        {"call":"watch","model":"gpt-6.1-sol","arguments":{
            "label":LABEL,"on":{"source":"presence","state":"arrived"},
            "prompt":PROMPT,"timeout_seconds":120
        }},
        {"say":OPENING}
    ]]});
    let mut world = World::start_configured(
        options,
        artifacts.root.join("presence.private"),
        &script,
        |root| {
            let path = root.join("configured.private/bridge.toml");
            let text = std::fs::read_to_string(&path).map_err(|_| "presence: missing fixture config")?;
            let text = text
                .replace("[live]\n", "[live]\nprotocol = \"realtime\"\n")
                .replace("delegate_model = 'gpt-5.4'", "delegate_model = 'gpt-6.1-sol'");
            std::fs::write(path, text).map_err(|_| "presence: cannot configure Realtime".into())
        },
        true,
        Some(1_796_626_200),
    )
    .await?;
    let result = tokio::time::timeout(wake::PHASE_CEILING, run(&mut world)).await;
    wake::retain_trace(&mut world, artifacts)?;
    let observed = world.provider.observed.clone();
    let closed = world.close().await;
    result.map_err(|_| "presence: turn sequence timed out")??;
    let (snapshot, trace) = closed?;
    wake::save_trace(&trace, &artifacts.root)?;
    verify(&trace, &snapshot, &observed.borrow(), artifacts)?;
    Ok(trace)
}

async fn run(world: &mut World) -> Result<(), String> {
    world.presence_camera("open").await?;
    world.satellite.wake().await?;
    world.connected().await?;
    world.provider.control(Control::Delegate(0)).await?;
    world
        .wait(
            "runner arm and handback",
            |world| world.provider.count("models") == 2 && world.count("delegation.resolved") == 1,
            20,
        )
        .await?;
    let output = oracle::decode(&world.provider.observed.borrow()["models"][1]["outputs"][0]);
    if output != Some(json!({"id":"w_1","label":LABEL,"state":"armed"})) {
        return Err("presence: wrong runner arm receipt".into());
    }
    in_session::play_realtime(world, 0, OPENING).await?;
    world
        .wait("closed and parked", |world| world.count("session.parked") == 1, 100)
        .await?;
    quiet_while_parked(world).await?;
    inject_motion(world).await?;
    world.run_id = "run-2";
    world
        .wait(
            "arrival delivered in reopened call",
            |world| {
                world.count("wake.delivered") == 1
                    && world.provider.count("realtime_inputs") == 1
                    && world.provider.count("realtime_responses") == 1
            },
            100,
        )
        .await?;
    in_session::play_realtime(world, 1, REPLY).await?;
    world
        .wait("resumed session ended", |world| world.count("session.ended") == 1, 100)
        .await
}

async fn inject_motion(world: &mut World) -> Result<(), String> {
    for pattern in ["shifted", "flat", "shifted", "flat"] {
        world.presence_camera(pattern).await?;
        world.step(PERIOD_MS).await?;
        if world.count("watch.fired") == 1 {
            return Ok(());
        }
    }
    Err("presence: no watch fire after alternating motion frames".into())
}

async fn quiet_while_parked(world: &mut World) -> Result<(), String> {
    let media = world.provider.received_media();
    let audio = world.satellite.observed.borrow().played;
    let start = world.epoch();
    for _ in 0..PARK_MS / PERIOD_MS {
        world.presence_camera("flat").await?;
        world.step(PERIOD_MS).await?;
    }
    world.provider.tick().await?;
    if world.epoch() - start != PARK_MS
        || world.provider.received_media() != media
        || world.satellite.observed.borrow().played != audio
        || world.count("watch.fired") != 0
        || world.count("session.ended") != 0
    {
        return Err("presence: early fire, session end, or outbound media during the parked interval".into());
    }
    Ok(())
}

fn verify(trace: &Trace, snapshot: &Value, observed: &Value, artifacts: &mut Artifacts) -> Result<(), String> {
    let edges: Vec<_> = trace
        .records
        .iter()
        .filter(|row| {
            matches!(
                row["event"].as_str(),
                Some(
                    "call.realtime_start_sent"
                        | "session.parked"
                        | "watch.fired"
                        | "session.unparked"
                        | "wake.delivered"
                )
            )
        })
        .collect();
    let [first, park, fired, second, resume, delivered] = edges.as_slice() else {
        return Err("presence: expected one parked wake and exactly two call starts".into());
    };
    if first["event"] != "call.realtime_start_sent"
        || park["event"] != "session.parked"
        || fired["event"] != "watch.fired"
        || fired["method"] != "motion"
        || second["event"] != "call.realtime_start_sent"
        || resume["event"] != "session.unparked"
        || resume["by"] != "wake"
        || delivered["event"] != "wake.delivered"
        || delivered["origin"] != "watch"
        || delivered["via"] != "start"
        || park["run_id"] != "run-1"
        || delivered["run_id"] != "run-2"
        || park["session_id"].as_str().is_none()
        || resume["session_id"] != park["session_id"]
        || delivered["session_id"] != park["session_id"]
        || snapshot["calls"] != 2
        || snapshot["external"] != 0
    {
        return Err("presence: wrong method, call order, session identity, or delivery".into());
    }
    let facts = startup_facts(observed)?;
    artifacts.event(
        "sim.parked_presence_watch",
        None,
        Some(
            &json!({
                "calls":2,"parked_ms":PARK_MS,"method":"motion","delivered_via":"start",
                "same_session":true,"wake_deliveries":1,"parked_audio":0,"parked_images":0,"facts":facts
            })
            .to_string(),
        ),
    )?;
    artifacts.checks.insert("parked_presence_watch".into(), true);
    Ok(())
}

fn startup_facts(observed: &Value) -> Result<Value, String> {
    let item = observed["realtime_inputs"]
        .as_array()
        .filter(|items| items.len() == 1)
        .and_then(|items| items[0].as_str())
        .ok_or("presence: expected one startup item")?;
    let (text, params) = item.split_once("\n```json\n").ok_or("presence: missing wake facts")?;
    let facts: Value = params
        .strip_suffix("\n```")
        .and_then(|body| serde_json::from_str(body).ok())
        .ok_or("presence: malformed facts")?;
    let presence = &facts["fired"]["presence"];
    if !text.starts_with("[Wake w_1 · watch \"Return\" · fired ")
        || !text.lines().any(|line| line == PROMPT)
        || presence["state"] != "arrived"
        || presence["method"] != "motion"
        || presence["absent_seconds"].as_u64().is_none_or(|seconds| seconds < 40)
        || presence.get("people") != Some(&Value::Null)
    {
        return Err(format!("presence: wrong startup item or motion facts {facts}"));
    }
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_facts_failure_is_private() {
        let facts = json!({"fired":{"presence":{
            "state":"fixture-invalid","method":"motion","absent_seconds":40,"people":null
        }}});
        let observed = json!({"realtime_inputs":[format!("[Wake w_1 · watch \"{LABEL}\" · fired fixture]\n{PROMPT}\n```json\n{facts}\n```")]});
        let error = startup_facts(&observed).unwrap_err();
        assert!(
            error == "presence: wrong startup item or motion facts",
            "unexpected presence diagnostic"
        );
    }
}
