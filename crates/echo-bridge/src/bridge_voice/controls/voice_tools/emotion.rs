//! The runner's `show_emotion` tool (owner, 2026-12-04): a face on the screen
//! for its whole duration, held over speaking and thinking, then the face
//! returns to what the call is doing. It projects
//! `UiState::Emotion` through the presentation, like the spoof MCP's
//! `ui.show_emotion`, and the active pack's emote clip draws it. A name the
//! pack has no clip for is skipped: the pack's own face stays and no text
//! face is drawn (owner, 2026-12-04). The GPT-Live (v3) voice has no function
//! tools, so it asks the runner for a face with a hand-off; a Realtime API (v2)
//! voice calls `show_emotion` itself, from the call's data channel (owner,
//! 2026-12-08), traced first as `emotion.direct`. A refused call is a tool
//! error and never ends the turn. Under a
//! VRM pack the face may be any emote in the library, which the runner reads
//! and writes with the tools in `emotes/library.rs` (ADR 0054). A call with
//! `steps` instead of `name` shows faces one after another, each for its own
//! duration (owner, 2026-12-11: the agent picks a fitting emote for each
//! count and times them, such as counting to ten on her fingers); any later
//! call or a clear ends what is left of it.
use super::Tools;
use crate::{
    bridge_mcp::bridge_presentation::Presentation,
    bridge_runtime::bridge_screen::{Screen, emotion},
    bridge_trace::Trace,
};
use echo_agent_api::{ToolResult, ToolSpec};
use echo_screen_server::{EmoteArt, EmoteChanges};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

#[path = "emotes/library.rs"]
mod library;

pub(crate) const TOOL: &str = "show_emotion";
/// Every face tool, `show_emotion` first.
pub(crate) const TOOLS: [&str; 5] = [TOOL, library::LIST, library::GET, library::SAVE, library::REMOVE];
/// How long a face shows when the call names no duration.
pub(super) const DEFAULT_MS: u64 = 4_000;
/// What a realtime voice does after its own call shows a face: the reply
/// asked for next answers the rest of the turn, or stays silent.
pub(crate) const SHOWN_NEXT: &str = "Shown on the screen. Now answer out loud anything else the user asked in \
     that turn. If they asked for nothing else, call remain_silent and say nothing.";
/// After a call that showed nothing.
pub(crate) const NOT_SHOWN_NEXT: &str = "Nothing was shown. If the user asked only for this, say briefly that \
     you couldn't show it. Otherwise answer out loud the rest of what they asked.";
/// A face is a moment, never a state: requests are clamped into this range.
pub(super) const MIN_MS: u64 = 500;
pub(super) const MAX_MS: u64 = 8_000;
/// A sequence: at most this many steps, and this long in all.
pub(super) const MAX_STEPS: usize = 12;
pub(super) const MAX_SEQUENCE_MS: u64 = 20_000;
/// A step's face outlasts its turn by this much, so the next step replaces
/// it rather than the screen dropping back between the two.
const STEP_OVERLAP: Duration = Duration::from_millis(1_000);

/// Which emotes the screen can draw.
#[derive(Clone)]
pub(crate) enum Art {
    /// The served screen's active pack, as its page last loaded it.
    Pack(EmoteArt),
    /// A fixed set, for tests without a page.
    #[cfg(test)]
    Drawn(&'static [&'static str]),
}

impl Art {
    /// Whether any pack could draw `name`: a clip, a built-in or a saved emote.
    async fn knows(&self, name: &str) -> bool {
        match self {
            Self::Pack(art) => art.knows(name).await,
            #[cfg(test)]
            Self::Drawn(names) => {
                let names: &[&str] = names;
                echo_screen_server::BUILTIN_EMOTES.contains(&name) || names.contains(&name)
            }
        }
    }

    /// The served screen's art; none for a fixed set.
    #[cfg_attr(
        not(test),
        expect(clippy::unnecessary_wraps, reason = "a fixed test set has no pack")
    )]
    fn pack(&self) -> Option<&EmoteArt> {
        match self {
            Self::Pack(art) => Some(art),
            #[cfg(test)]
            Self::Drawn(_) => None,
        }
    }

    async fn draws(&self, name: &str) -> bool {
        match self {
            Self::Pack(art) => art.draws(name).await,
            #[cfg(test)]
            Self::Drawn(names) => {
                // Shorten the 'static lifetime to the name's for the lookup.
                let names: &[&str] = names;
                names.contains(&name)
            }
        }
    }
}

/// One bridge's faces: offered only where a screen is served.
#[derive(Clone)]
pub(crate) struct Faces {
    presentation: Presentation,
    trace: Trace,
    art: Art,
    /// The voice calls `show_emotion` itself: a Realtime API (v2) call.
    direct: bool,
    /// Bumped by every call and clear: a sequence plays on only while it is
    /// the last thing asked for. Held while a step goes up.
    latest: Arc<Mutex<u64>>,
}

/// One face of a call: its name, the duration asked for, the one shown.
struct Step<'a> {
    name: &'a str,
    requested: Option<u64>,
    duration: u64,
}

impl Faces {
    pub(crate) fn new(presentation: Presentation, trace: Trace, art: Art) -> Self {
        Self {
            presentation,
            trace,
            art,
            direct: false,
            latest: Arc::default(),
        }
    }

    /// The voice of a call on `protocol`: a realtime (v2) one shows faces itself.
    #[must_use]
    pub(crate) fn voiced(mut self, protocol: echo_config::LiveProtocol) -> Self {
        self.direct = protocol == echo_config::LiveProtocol::Realtime;
        self
    }

    /// Whether the screen can draw the face `name` now.
    pub(crate) async fn draws(&self, name: &str) -> bool {
        self.art.draws(name).await
    }

    /// Wakes each time the faces the screen draws change; none for a fixed set.
    pub(crate) async fn art_changes(&self) -> Option<EmoteChanges> {
        Some(self.art.pack()?.changes().await)
    }

    /// A face needs a served screen; a headless bridge is offered none.
    pub(crate) fn offered(screen: &Screen, trace: &Trace) -> Option<Self> {
        let art = Art::Pack(screen.emote_art()?);
        Some(Self::new(screen.presentation.clone(), trace.clone(), art))
    }

    /// `show_emotion` and the library tools, in that order.
    pub(in crate::bridge_voice) fn specs() -> impl Iterator<Item = ToolSpec> {
        std::iter::once(Self::spec()).chain(library::specs())
    }

    pub(in crate::bridge_voice) fn spec() -> ToolSpec {
        ToolSpec {
            name: TOOL.into(),
            description: "Make a face on the Echo's screen for a moment, then the face returns. Use it \
                sparingly, when the tone calls for it, and never instead of an answer."
                .into(),
            input_schema: json!({"type":"object","properties":{
                    "name":{"type":"string","description":format!(
                        "An emote's name. Built in: {}. list_emotes also lists those saved on this Echo.",
                        echo_screen_server::BUILTIN_EMOTES.join(", "))},
                    "duration_ms":{"type":"integer","minimum":MIN_MS,"maximum":MAX_MS,
                        "description":"Milliseconds the face shows, 500 to 8000; default 4000."},
                    "steps":{"type":"array","minItems":2,"maxItems":MAX_STEPS,
                        "description":"Instead of name: faces shown one after another, such as counting on her \
                            fingers or a short routine. Pick the emote for each step and how long it shows, 500 to \
                            8000 ms; at most 20000 ms in all. A later call stops the rest.",
                        "items":{"type":"object","properties":{
                                "name":{"type":"string","description":"An emote's name, as for name."},
                                "duration_ms":{"type":"integer","minimum":MIN_MS,"maximum":MAX_MS}},
                            "required":["name","duration_ms"],"additionalProperties":false}}},
                "additionalProperties":false}),
        }
    }

    /// Show one face, or the faces of `steps` in turn. Each face reaches the
    /// trace as `emotion.shown`, with the duration shown and the one asked for
    /// (null when the call named none), and a step's index; a sequence is
    /// traced first as `emotion.sequence`. When no face goes up, the reason
    /// is traced as `emotion.skipped`. Every name is checked before the first
    /// face goes up.
    pub(crate) async fn call(&self, args: &Value) -> ToolResult {
        let steps = match read(args) {
            Ok(steps) => steps,
            Err(error) => return failure(error),
        };
        if steps.len() > 1 && steps.iter().map(|step| step.duration).sum::<u64>() > MAX_SEQUENCE_MS {
            return failure("sequence_too_long");
        }
        for step in &steps {
            if emotion::face(step.name).is_none() || !self.art.knows(step.name).await {
                return failure("unknown_emotion");
            }
        }
        for step in &steps {
            // No clip: the pack's face stays, never a text face (owner, 2026-12-04).
            if !self.art.draws(step.name).await {
                return self.skipped(step.name, "no_art");
            }
        }
        let start = Instant::now();
        let Some(generation) = self.ask() else {
            return failure("screen_unavailable");
        };
        if let [step] = steps.as_slice() {
            if let Err(refused) = self.put(step, None, start, start, generation) {
                return refused;
            }
            let capped = step.requested.is_some_and(|requested| requested != step.duration);
            return ToolResult {
                content: json!({ "shown": step.name, "duration_ms": step.duration, "capped": capped }),
                is_error: false,
            };
        }
        let rows: Vec<Value> = steps
            .iter()
            .map(|step| json!({ "name": step.name, "duration_ms": step.duration }))
            .collect();
        self.record("emotion.sequence", json!({ "steps": rows }));
        let last = steps.len() - 1;
        if let Err(refused) = self.put(&steps[0], Some((0, last)), start, start, generation) {
            return refused;
        }
        let total: u64 = steps.iter().map(|step| step.duration).sum();
        let capped = steps
            .iter()
            .any(|step| step.requested.is_some_and(|requested| requested != step.duration));
        let names: Vec<&str> = steps.iter().map(|step| step.name).collect();
        let owned: Vec<(String, Option<u64>, u64)> = steps
            .iter()
            .map(|step| (step.name.to_owned(), step.requested, step.duration))
            .collect();
        let faces = self.clone();
        tokio::spawn(async move { faces.play_on(owned, start, generation).await });
        ToolResult {
            content: json!({ "shown": names, "duration_ms": total, "capped": capped }),
            is_error: false,
        }
    }

    /// The steps after the first, each at its turn, while nothing newer was asked.
    async fn play_on(self, steps: Vec<(String, Option<u64>, u64)>, start: Instant, generation: u64) {
        let last = steps.len() - 1;
        let mut at = start;
        for (index, (name, requested, duration)) in steps.iter().enumerate().skip(1) {
            at += Duration::from_millis(steps[index - 1].2);
            tokio::time::sleep_until(at).await;
            let step = Step {
                name,
                requested: *requested,
                duration: *duration,
            };
            if self.put(&step, Some((index, last)), start, at, generation).is_err() {
                return;
            }
        }
    }

    /// A new request: whatever sequence is playing stops at its next step.
    fn ask(&self) -> Option<u64> {
        let mut latest = self.latest.lock().ok()?;
        *latest += 1;
        Some(*latest)
    }

    /// Put one face up at `at` while `generation` is the latest request. A
    /// step that is not the last stays up past its turn, for the next to
    /// replace. The error is the call's result: a skip, or a failure.
    fn put(
        &self,
        step: &Step<'_>,
        place: Option<(usize, usize)>,
        start: Instant,
        at: Instant,
        generation: u64,
    ) -> Result<(), ToolResult> {
        let state = emotion::face(step.name).ok_or_else(|| failure("unknown_emotion"))?;
        let overlap = match place {
            Some((index, last)) if index < last => STEP_OVERLAP,
            _ => Duration::ZERO,
        };
        let deadline = at
            .checked_add(Duration::from_millis(step.duration) + overlap)
            .ok_or_else(|| failure("invalid_arguments"))?;
        let latest = self.latest.lock().map_err(|_| failure("screen_unavailable"))?;
        if *latest != generation {
            return Err(failure("superseded"));
        }
        match self.presentation.show_emotion(state, deadline) {
            Ok(true) => (),
            // Muted, or a card is up: not an error, so the turn does not retry it.
            Ok(false) => return Err(self.skipped(step.name, "screen_busy")),
            Err(_) => return Err(failure("screen_unavailable")),
        }
        drop(latest);
        let mut row = json!({ "name": step.name, "duration_ms": step.duration, "requested_ms": step.requested });
        if let Some((index, _)) = place {
            row["step"] = index.into();
            row["at_ms"] = u64::try_from(at.duration_since(start).as_millis())
                .unwrap_or(u64::MAX)
                .into();
        }
        self.record("emotion.shown", row);
        Ok(())
    }

    /// The voice's own `show_emotion` call: its arguments as the model sent
    /// them (a JSON string), to the result's text. Malformed arguments are an
    /// error result, like any refused call. A reply follows the result, so it
    /// says what that reply holds (`next`).
    pub(crate) async fn direct(&self, arguments: &str) -> String {
        let args = serde_json::from_str::<Value>(arguments).unwrap_or(Value::Null);
        let name = args["name"].as_str().filter(|name| emotion::face(name).is_some());
        let steps = args["steps"].as_array().map(|steps| {
            steps
                .iter()
                .map(|step| step["name"].as_str().filter(|name| emotion::face(name).is_some()))
                .collect::<Vec<_>>()
        });
        self.record("emotion.direct", json!({ "name": name, "steps": steps }));
        let mut result = self.call(&args).await.content;
        let next = if result.get("shown").is_some() {
            SHOWN_NEXT
        } else {
            NOT_SHOWN_NEXT
        };
        if let Some(fields) = result.as_object_mut() {
            fields.insert("next".to_owned(), next.into());
        }
        result.to_string()
    }

    /// End the face early, if one is up: the screen returns to what the call
    /// is doing. Traced as `emotion.cleared`; false when the screen is gone.
    pub(crate) fn clear(&self) -> bool {
        if self.ask().is_none() || self.presentation.clear_emotion().is_err() {
            return false;
        }
        self.record("emotion.cleared", json!({}));
        true
    }

    /// Run `show_emotion` or a library tool; none for any other name.
    pub(crate) async fn call_tool(&self, name: &str, args: &Value) -> Option<ToolResult> {
        if name == TOOL {
            return Some(self.call(args).await);
        }
        self.library_tool(name, args).await
    }

    /// Not an error, so the call goes on and the turn does not retry it.
    fn skipped(&self, name: &str, reason: &str) -> ToolResult {
        self.record("emotion.skipped", json!({ "name": name, "reason": reason }));
        ToolResult {
            content: json!({ "skipped": name, "reason": reason }),
            is_error: false,
        }
    }

    /// A failed trace row never fails the call.
    fn record(&self, kind: &str, fields: Value) {
        let mut trace = self.trace.clone();
        let run = trace.current_run().ok().flatten();
        let _ = trace.record(kind, run.as_deref(), fields);
    }
}

impl Tools {
    /// The faces' guidance joins whatever prompts were admitted, so an owner
    /// prompt file that predates the tool cannot leave it unused.
    pub(super) fn append_faces(&self, runner: &mut String, voice: &mut String) {
        if let Some(faces) = &self.faces {
            runner.push_str("\n\n");
            runner.push_str(echo_config::RUNNER_EMOTION_GUIDANCE);
            voice.push_str("\n\n");
            voice.push_str(if faces.direct {
                echo_config::REALTIME_EMOTION_GUIDANCE
            } else {
                echo_config::LIVE_EMOTION_GUIDANCE
            });
        }
    }

    /// The voice's own tools on a realtime (v2) call.
    pub(in crate::bridge_voice) fn client_tools(&self) -> Vec<crate::bridge_codex::ClientTool> {
        let mut tools = Vec::new();
        if self.realtime
            && let Some(timers) = &self.timers
        {
            tools.extend(timers.client_tools());
        }
        let Some(faces) = self.faces.clone().filter(|faces| faces.direct) else {
            return tools;
        };
        let run = move |arguments: String| {
            let faces = faces.clone();
            async move { faces.direct(&arguments).await }
        };
        tools.push(crate::bridge_codex::ClientTool::new(Faces::spec(), run));
        tools
    }

    pub(super) fn faces(&self) -> Option<Faces> {
        self.faces.clone()
    }
}

/// The faces a call asks for: one for `name`, or each of `steps` in order,
/// with the duration asked for (if any) and the clamped duration shown.
fn read(args: &Value) -> Result<Vec<Step<'_>>, &'static str> {
    let object = args.as_object().ok_or("invalid_arguments")?;
    if object
        .keys()
        .any(|key| !matches!(key.as_str(), "name" | "duration_ms" | "steps"))
    {
        return Err("invalid_arguments");
    }
    match (object.get("name"), object.get("steps")) {
        (Some(_), None) => Ok(vec![one(object, false)?]),
        (None, Some(steps)) if !object.contains_key("duration_ms") => {
            let steps = steps.as_array().ok_or("invalid_arguments")?;
            if !(2..=MAX_STEPS).contains(&steps.len()) {
                return Err("invalid_arguments");
            }
            steps
                .iter()
                .map(|step| {
                    let step = step.as_object().ok_or("invalid_arguments")?;
                    if step.keys().any(|key| key != "name" && key != "duration_ms") {
                        return Err("invalid_arguments");
                    }
                    one(step, true)
                })
                .collect()
        }
        _ => Err("invalid_arguments"),
    }
}

/// One face's name and duration; a step must name its duration.
fn one(object: &serde_json::Map<String, Value>, timed: bool) -> Result<Step<'_>, &'static str> {
    let name = object.get("name").and_then(Value::as_str).ok_or("invalid_arguments")?;
    let requested = match object.get("duration_ms") {
        None if timed => return Err("invalid_arguments"),
        None => None,
        Some(value) => Some(value.as_u64().ok_or("invalid_arguments")?),
    };
    let duration = requested.unwrap_or(DEFAULT_MS).clamp(MIN_MS, MAX_MS);
    Ok(Step {
        name,
        requested,
        duration,
    })
}

fn failure(error: &str) -> ToolResult {
    ToolResult {
        content: json!({ "error": error }),
        is_error: true,
    }
}

#[cfg(test)]
#[path = "emotion_tests.rs"]
mod tests;
