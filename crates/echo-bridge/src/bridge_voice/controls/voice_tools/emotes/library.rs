//! The runner's emote library tools (ADR 0054, docs/emotes.md):
//! `list_emotes`, `get_emote`, `save_emote` and `remove_emote`. The screen
//! server owns the library and validates every definition; these tools only
//! read the arguments, map the answers and trace what changed. A refusal is a
//! tool error that names the field, never its value, and never ends the turn.
use super::Faces;
use echo_agent_api::{ToolResult, ToolSpec};
use echo_screen_server::{EmoteArt, EmoteError, EmoteSummary, MAX_EMOTES, emote_rules};
use serde_json::{Map, Value, json};

pub(super) const LIST: &str = "list_emotes";
pub(super) const GET: &str = "get_emote";
pub(super) const SAVE: &str = "save_emote";
pub(super) const REMOVE: &str = "remove_emote";

/// The tools' descriptions: the integration tests compare them exactly.
const LIST_ABOUT: &str = "List the emotes show_emotion can play, with what each looks like, and the rules a saved \
    emote follows. `drawable` says whether the screen plays library emotes now; `clips` are the active pack's own \
    faces.";
const GET_ABOUT: &str = "Read an emote's definition, to change it. Version 0 is a built-in's own.";
const SAVE_ABOUT: &str = "Save an emote, a short movement of the screen character that show_emotion plays, as \
    its name's next version; a built-in name overrides the built-in. Bones rotate [x, y, z] degrees from a T-pose \
    with the arms straight out: head x > 0 nods down, y > 0 turns to her left, z > 0 tilts to her right shoulder; \
    spine x > 0 leans forward; leftUpperArm z -70 and rightUpperArm z 70 put the arms at her sides; leftLowerArm \
    y < 0 and rightLowerArm y > 0 bend the elbows. A keyframe with only t_ms returns to her own pose. list_emotes \
    gives the rules; a refusal names the field and the reason.";
const REMOVE_ABOUT: &str = "Remove a saved emote and all its versions. Removing a saved built-in name brings the \
    built-in back.";

pub(super) fn specs() -> [ToolSpec; 4] {
    let name = json!({"type":"string","description":"The emote's name, as list_emotes gives it."});
    let spec = |name: &str, description: &str, input_schema| ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema,
    };
    [
        spec(
            LIST,
            LIST_ABOUT,
            json!({"type":"object","properties":{},"additionalProperties":false}),
        ),
        spec(
            GET,
            GET_ABOUT,
            json!({"type":"object","properties":{"name":name,
                    "version":{"type":"integer","description":"Default: the current version."}},
                "required":["name"],"additionalProperties":false}),
        ),
        // The screen server checks every rule and names the field it refuses.
        spec(
            SAVE,
            SAVE_ABOUT,
            json!({"type":"object","properties":{"emote":{"type":"object",
                    "description":"The definition: format, name, description, duration_ms, loop and keyframes.",
                    "properties":{}}},
                "required":["emote"],"additionalProperties":false}),
        ),
        spec(
            REMOVE,
            REMOVE_ABOUT,
            json!({"type":"object","properties":{"name":name},"required":["name"],"additionalProperties":false}),
        ),
    ]
}

impl Faces {
    /// Run one library tool; none for any other name.
    pub(super) async fn library_tool(&self, name: &str, args: &Value) -> Option<ToolResult> {
        let args = args.as_object();
        Some(match name {
            LIST => self.list(args).await,
            GET => self.get(args).await,
            SAVE => self.save(args).await,
            REMOVE => self.remove(args).await,
            _ => return None,
        })
    }

    async fn list(&self, args: Option<&Map<String, Value>>) -> ToolResult {
        if !args.is_some_and(Map::is_empty) {
            return refused("invalid_arguments");
        }
        let (summaries, drawable, clips) = match self.art.pack() {
            Some(art) => (art.summaries(), art.vrm().await, art.clips().await),
            None => (Vec::new(), false, Vec::new()),
        };
        let emotes: Vec<Value> = summaries.iter().map(summary).collect();
        answer(json!({ "emotes": emotes, "drawable": drawable, "clips": clips, "rules": emote_rules() }))
    }

    async fn get(&self, args: Option<&Map<String, Value>>) -> ToolResult {
        let Some((name, version)) = args.and_then(name_and_version) else {
            return refused("invalid_arguments");
        };
        let Some(art) = self.art.pack() else {
            return refused("unknown_emote");
        };
        match art.get(name, version).await {
            Ok(found) => answer(json!({"emote": found.emote.to_json(), "version": found.version,
                "versions": found.versions})),
            Err(error) => self.library_error(&error),
        }
    }

    async fn save(&self, args: Option<&Map<String, Value>>) -> ToolResult {
        let Some(emote) = args.filter(|args| args.len() == 1).and_then(|args| args.get("emote")) else {
            return refused("invalid_arguments");
        };
        let Some(library) = self.art.pack().and_then(EmoteArt::library) else {
            return refused("library_unavailable");
        };
        match library.save(emote.clone()).await {
            Ok(written) => {
                self.record(
                    "emote.saved",
                    json!({"name": written.name, "version": written.version, "created": written.created,
                        "keyframes": written.keyframes}),
                );
                answer(json!({"saved": written.name, "version": written.version, "created": written.created}))
            }
            Err(error) => self.library_error(&error),
        }
    }

    async fn remove(&self, args: Option<&Map<String, Value>>) -> ToolResult {
        let Some((name, None)) = args.and_then(name_and_version) else {
            return refused("invalid_arguments");
        };
        let Some(library) = self.art.pack().and_then(EmoteArt::library) else {
            return refused("library_unavailable");
        };
        match library.remove(name).await {
            Ok(restored) => {
                self.record("emote.removed", json!({"name": name, "builtin_restored": restored}));
                answer(json!({"removed": name, "builtin_restored": restored}))
            }
            Err(error) => self.library_error(&error),
        }
    }

    /// A refused definition is traced as `emote.refused`: the field and the
    /// reason, never the value.
    fn library_error(&self, error: &EmoteError) -> ToolResult {
        match error {
            EmoteError::Invalid(refusal) => {
                self.record(
                    "emote.refused",
                    json!({"field": refusal.field, "reason": refusal.reason}),
                );
                ToolResult {
                    content: json!({"error": "invalid_emote", "field": refusal.field, "reason": refusal.reason}),
                    is_error: true,
                }
            }
            EmoteError::Full => ToolResult {
                content: json!({"error": "library_full", "limit": MAX_EMOTES}),
                is_error: true,
            },
            EmoteError::Unknown => refused("unknown_emote"),
            EmoteError::Builtin => refused("builtin_emote"),
            EmoteError::Storage => refused("storage_failed"),
        }
    }
}

/// The `name`, and the `version` if the call named one; none for anything else.
fn name_and_version(args: &Map<String, Value>) -> Option<(&str, Option<u32>)> {
    if args.keys().any(|key| key != "name" && key != "version") {
        return None;
    }
    let name = args.get("name")?.as_str()?;
    let version = match args.get("version") {
        None => None,
        Some(version) => Some(u32::try_from(version.as_u64()?).ok()?),
    };
    Some((name, version))
}

fn summary(emote: &EmoteSummary) -> Value {
    json!({"name": emote.name, "description": emote.description, "version": emote.version,
        "builtin": emote.builtin, "overridden": emote.overridden})
}

fn answer(content: Value) -> ToolResult {
    ToolResult {
        content,
        is_error: false,
    }
}

fn refused(error: &str) -> ToolResult {
    ToolResult {
        content: json!({ "error": error }),
        is_error: true,
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
