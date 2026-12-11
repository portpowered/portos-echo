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
//! and writes with the tools in `emotes/library.rs` (ADR 0054).
use super::Tools;
use crate::{
    bridge_mcp::bridge_presentation::Presentation,
    bridge_runtime::bridge_screen::{Screen, emotion},
    bridge_trace::Trace,
};
use echo_agent_api::{ToolResult, ToolSpec};
use echo_screen_server::{EmoteArt, EmoteChanges};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

#[path = "emotes/library.rs"]
mod library;

pub(crate) const TOOL: &str = "show_emotion";
/// Every face tool, `show_emotion` first.
pub(crate) const TOOLS: [&str; 5] = [TOOL, library::LIST, library::GET, library::SAVE, library::REMOVE];
/// How long a face shows when the call names no duration, unless one pass
/// of its emote lasts longer (such as `count_to_ten`).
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

    /// One pass of the emote `name`; none when no definition is known.
    fn length_ms(&self, name: &str) -> Option<u64> {
        match self {
            Self::Pack(art) => art.length_ms(name).map(u64::from),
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
}

impl Faces {
    pub(crate) fn new(presentation: Presentation, trace: Trace, art: Art) -> Self {
        Self {
            presentation,
            trace,
            art,
            direct: false,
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
                        "description":"Milliseconds the face shows, 500 to 8000; default 4000, or the emote's own length when longer."}},
                "required":["name"],"additionalProperties":false}),
        }
    }

    /// Show one face. The name reaches the trace as `emotion.shown`, with the
    /// duration shown and the one asked for (null when the call named none),
    /// or with the reason as `emotion.skipped` when no face goes up.
    pub(crate) async fn call(&self, args: &Value) -> ToolResult {
        let (name, requested) = match read(args) {
            Ok(request) => request,
            Err(error) => return failure(error),
        };
        let length = self.art.length_ms(name).unwrap_or_default();
        let duration = requested.unwrap_or(DEFAULT_MS.max(length)).clamp(MIN_MS, MAX_MS);
        let Some(state) = emotion::face(name) else {
            return failure("unknown_emotion");
        };
        if !self.art.knows(name).await {
            return failure("unknown_emotion");
        }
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

    /// The voice's own `show_emotion` call: its arguments as the model sent
    /// them (a JSON string), to the result's text. Malformed arguments are an
    /// error result, like any refused call. A reply follows the result, so it
    /// says what that reply holds (`next`).
    pub(crate) async fn direct(&self, arguments: &str) -> String {
        let args = serde_json::from_str::<Value>(arguments).unwrap_or(Value::Null);
        let name = args["name"].as_str().filter(|name| emotion::face(name).is_some());
        self.record("emotion.direct", json!({ "name": name }));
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
        if self.presentation.clear_emotion().is_err() {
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

    /// The voice's own tools on a realtime (v2) call: `show_emotion` while the
    /// screen draws faces. The library tools stay with the runner.
    pub(in crate::bridge_voice) fn client_tools(&self) -> Vec<crate::bridge_codex::ClientTool> {
        let Some(faces) = self.faces.clone().filter(|faces| faces.direct) else {
            return Vec::new();
        };
        let run = move |arguments: String| {
            let faces = faces.clone();
            async move { faces.direct(&arguments).await }
        };
        vec![crate::bridge_codex::ClientTool::new(Faces::spec(), run)]
    }

    pub(super) fn faces(&self) -> Option<Faces> {
        self.faces.clone()
    }
}

/// The name and the duration asked for, if any.
fn read(args: &Value) -> Result<(&str, Option<u64>), &'static str> {
    let object = args.as_object().ok_or("invalid_arguments")?;
    if object.keys().any(|key| key != "name" && key != "duration_ms") {
        return Err("invalid_arguments");
    }
    let name = object.get("name").and_then(Value::as_str).ok_or("invalid_arguments")?;
    let requested = match object.get("duration_ms") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or("invalid_arguments")?),
    };
    Ok((name, requested))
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
