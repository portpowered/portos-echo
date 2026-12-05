//! The runner's `show_emotion` tool (owner, 2026-12-04): a face on the screen
//! for its whole duration, held over speaking and thinking, then the face
//! returns to what the call is doing. It projects
//! `UiState::Emotion` through the presentation, like the spoof MCP's
//! `ui.show_emotion`, and the active pack's emote clip draws it. A name the
//! pack has no clip for is skipped: the pack's own face stays and no text
//! face is drawn (owner, 2026-12-04). The Live voice has no function tools at
//! the pinned app server, so the voice asks the runner for a face with a
//! hand-off. A refused call is a tool error and never ends the turn.
use super::Tools;
use crate::{
    bridge_mcp::bridge_presentation::Presentation,
    bridge_runtime::bridge_screen::{Screen, emotion},
    bridge_trace::Trace,
};
use echo_agent_api::{ToolResult, ToolSpec};
use echo_screen_server::EmoteArt;
use serde_json::{Value, json};
use std::{collections::BTreeSet, time::Duration};
use tokio::{sync::watch, time::Instant};

pub(crate) const TOOL: &str = "show_emotion";
/// How long a face shows when the call names no duration.
pub(super) const DEFAULT_MS: u64 = 4_000;
/// A face is a moment, never a state: requests are clamped into this range.
pub(super) const MIN_MS: u64 = 500;
pub(super) const MAX_MS: u64 = 8_000;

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
}

impl Faces {
    pub(crate) fn new(presentation: Presentation, trace: Trace, art: Art) -> Self {
        Self {
            presentation,
            trace,
            art,
        }
    }

    /// Whether the screen can draw the face `name` now.
    pub(crate) async fn draws(&self, name: &str) -> bool {
        self.art.draws(name).await
    }

    /// Wakes each time the faces the screen draws change; none for a fixed set.
    pub(crate) async fn art_changes(&self) -> Option<watch::Receiver<BTreeSet<String>>> {
        match &self.art {
            Art::Pack(art) => Some(art.changes().await),
            #[cfg(test)]
            Art::Drawn(_) => None,
        }
    }

    /// A face needs a served screen; a headless bridge is offered none.
    pub(crate) fn offered(screen: &Screen, trace: &Trace) -> Option<Self> {
        let art = Art::Pack(screen.emote_art()?);
        Some(Self::new(screen.presentation.clone(), trace.clone(), art))
    }

    pub(in crate::bridge_voice) fn spec() -> ToolSpec {
        let names = emotion::NAMES;
        ToolSpec {
            name: TOOL.into(),
            description: "Make a face on the Echo's screen for a moment, then the face returns. Use it \
                sparingly, when the tone calls for it, and never instead of an answer."
                .into(),
            input_schema: json!({"type":"object","properties":{
                    "name":{"type":"string","enum":names},
                    "duration_ms":{"type":"integer","minimum":MIN_MS,"maximum":MAX_MS,
                        "description":"Milliseconds the face shows, 500 to 8000; default 4000."}},
                "required":["name"],"additionalProperties":false}),
        }
    }

    /// Show one face. The name reaches the trace as `emotion.shown`, with the
    /// duration shown and the one asked for (null when the call named none),
    /// or with the reason as `emotion.skipped` when no face goes up.
    pub(crate) async fn call(&self, args: &Value) -> ToolResult {
        let (name, requested, duration) = match read(args) {
            Ok(request) => request,
            Err(error) => return failure(error),
        };
        let Some(state) = emotion::face(name) else {
            return failure("unknown_emotion");
        };
        let Some(deadline) = Instant::now().checked_add(Duration::from_millis(duration)) else {
            return failure("invalid_arguments");
        };
        // No clip: the pack's face stays, never a text face (owner, 2026-12-04).
        if !self.art.draws(name).await {
            return self.skipped(name, "no_art");
        }
        match self.presentation.show_emotion(state, deadline) {
            Ok(true) => (),
            // Muted, or a card is up: not an error, so the turn does not retry it.
            Ok(false) => return self.skipped(name, "screen_busy"),
            Err(_) => return failure("screen_unavailable"),
        }
        self.record(
            "emotion.shown",
            json!({ "name": name, "duration_ms": duration, "requested_ms": requested }),
        );
        let capped = requested.is_some_and(|requested| requested != duration);
        ToolResult {
            content: json!({ "shown": name, "duration_ms": duration, "capped": capped }),
            is_error: false,
        }
    }

    /// End the face early, if one is up: the screen returns to what the call
    /// is doing. Traced as `emotion.cleared`; false when the screen is gone.
    pub(crate) fn clear(&self) -> bool {
        if self.presentation.clear_emotion().is_err() {
            return false;
        }
        self.record("emotion.cleared", json!({}));
        true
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
        if self.faces.is_some() {
            runner.push_str("\n\n");
            runner.push_str(echo_config::RUNNER_EMOTION_GUIDANCE);
            voice.push_str("\n\n");
            voice.push_str(echo_config::LIVE_EMOTION_GUIDANCE);
        }
    }

    pub(super) fn faces(&self) -> Option<Faces> {
        self.faces.clone()
    }
}

/// The name, the duration asked for (if any), and the clamped duration shown.
fn read(args: &Value) -> Result<(&str, Option<u64>, u64), &'static str> {
    let object = args.as_object().ok_or("invalid_arguments")?;
    if object.keys().any(|key| key != "name" && key != "duration_ms") {
        return Err("invalid_arguments");
    }
    let name = object.get("name").and_then(Value::as_str).ok_or("invalid_arguments")?;
    let requested = match object.get("duration_ms") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or("invalid_arguments")?),
    };
    let duration = requested.unwrap_or(DEFAULT_MS).clamp(MIN_MS, MAX_MS);
    Ok((name, requested, duration))
}

fn failure(error: &str) -> ToolResult {
    ToolResult {
        content: json!({ "error": error, "names": emotion::NAMES }),
        is_error: true,
    }
}

#[cfg(test)]
#[path = "emotion_tests.rs"]
mod tests;
