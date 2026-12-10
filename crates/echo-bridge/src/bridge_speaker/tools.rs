//! Local audio tools share the connected speaker and never disclose source paths.
use super::{
    Speaker,
    clip::{ClipError, DURATION, decode},
    clip_id, intake,
};
use crate::bridge_trace::Trace;
use echo_agent_api::{ToolResult, ToolSpec};
use serde_json::{Map, Value, json};
use std::{path::PathBuf, sync::Arc};

const PLAY: &str = "play_audio";
const STOP: &str = "stop_audio";
pub(crate) const NAMES: [&str; 2] = [PLAY, STOP];

pub(crate) fn specs() -> [ToolSpec; 2] {
    [
        ToolSpec {
            name: PLAY.into(),
            description: "Play a WAV or MP3 from a local path or HTTPS URL.".into(),
            input_schema: json!({
                "type":"object","properties":{
                    "path":{"type":"string"},
                    "url":{"type":"string","format":"uri","pattern":"^https://"},
                    "volume":{"type":"number","minimum":0,"maximum":1,"default":1},
                    "loop":{"type":"boolean","default":false}
                },
                "oneOf":[{"required":["path"]},{"required":["url"]}],
                "additionalProperties":false
            }),
        },
        ToolSpec {
            name: STOP.into(),
            description: "Stop one clip by ID, or all clips when no ID is supplied.".into(),
            input_schema: json!({"type":"object","properties":{"clip_id":{"type":"string"}},"additionalProperties":false}),
        },
    ]
}

#[derive(Clone)]
pub(crate) struct Audio {
    speaker: Arc<Speaker>,
    home: Option<PathBuf>,
    trace: Option<Trace>,
}

impl Audio {
    pub(crate) fn new(home: Option<PathBuf>, trace: Option<Trace>) -> Self {
        Self {
            speaker: Speaker::current(),
            home,
            trace,
        }
    }

    pub(crate) async fn call(&self, name: &str, args: &Value) -> Option<ToolResult> {
        let result = match name {
            PLAY => self.play(args).await,
            STOP => self.stop(args),
            _ => return None,
        };
        Some(match result {
            Ok(content) => ToolResult {
                content,
                is_error: false,
            },
            Err(error) => ToolResult {
                content: json!({"error":error.code()}),
                is_error: true,
            },
        })
    }

    async fn play(&self, args: &Value) -> Result<Value, ClipError> {
        self.play_with(args, || intake::https_builder().build().map_err(|_| ClipError::Fetch))
            .await
    }

    pub(super) async fn play_with(
        &self,
        args: &Value,
        https: impl FnOnce() -> Result<reqwest::Client, ClipError>,
    ) -> Result<Value, ClipError> {
        let play = Play::parse(args)?;
        if self.speaker.mixer().clip_count() == super::mixer::MAX_CLIPS {
            return Err(ClipError::Busy);
        }
        let permit = self
            .speaker
            .loading
            .0
            .clone()
            .try_acquire_owned()
            .map_err(|_| ClipError::Busy)?;
        let input = match play.source {
            Input::Path(path) => Payload::Local(self.home.clone().ok_or(ClipError::InvalidArguments)?, path),
            Input::Https(url) => {
                let client = https()?;
                Payload::Downloaded(intake::fetch(&client, url).await?)
            }
        };
        // The blocking task still owns its admission permit if the delegated
        // request is cancelled. Only the awaiting caller can publish a clip.
        let mut decoded = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let bytes = match input {
                Payload::Local(home, path) => intake::read(&home, &path)?,
                Payload::Downloaded(bytes) => bytes,
            };
            decode(&bytes, DURATION)
        })
        .await
        .map_err(|_| ClipError::Decode)??;
        decoded.gain = play.gain;
        decoded.looping = play.looping;
        let id = self.speaker.admit(decoded, self.trace.clone())?;
        Ok(json!({"clip_id":clip_id(id)}))
    }

    fn stop(&self, args: &Value) -> Result<Value, ClipError> {
        let args = object(args, &["clip_id"])?;
        match args.get("clip_id") {
            None => self.speaker.stop_clip(None),
            Some(id) => {
                let raw = id.as_str().ok_or(ClipError::InvalidArguments)?;
                if let Some(id) = raw.strip_prefix("clip-").and_then(|id| id.parse().ok())
                    && clip_id(id) == raw
                {
                    self.speaker.stop_clip(Some(id));
                }
            }
        }
        Ok(json!({}))
    }
}

enum Input {
    Path(String),
    Https(reqwest::Url),
}

enum Payload {
    Local(PathBuf, String),
    Downloaded(Vec<u8>),
}

struct Play {
    source: Input,
    gain: f32,
    looping: bool,
}

impl Play {
    fn parse(args: &Value) -> Result<Self, ClipError> {
        let args = object(args, &["path", "url", "volume", "loop"])?;
        let source = match (args.get("path"), args.get("url")) {
            (Some(Value::String(path)), None) => {
                intake::validate_path(path)?;
                Input::Path(path.clone())
            }
            (None, Some(Value::String(url))) => Input::Https(intake::url(url)?),
            _ => return Err(ClipError::InvalidArguments),
        };
        let gain = args
            .get("volume")
            .map_or(Some(1.0), Value::as_f64)
            .filter(|volume| (0.0..=1.0).contains(volume))
            .ok_or(ClipError::InvalidArguments)?;
        let looping = args
            .get("loop")
            .map_or(Some(false), Value::as_bool)
            .ok_or(ClipError::InvalidArguments)?;
        Ok(Self {
            source,
            gain: narrow_gain(gain),
            looping,
        })
    }
}

fn object<'a>(args: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, ClipError> {
    args.as_object()
        .filter(|args| args.keys().all(|key| keys.contains(&key.as_str())))
        .ok_or(ClipError::InvalidArguments)
}

fn narrow_gain(gain: f64) -> f32 {
    // JSON validation already bounded this to a finite unit gain. Preserve the
    // normal float rounding via the standard parser without a lossy cast.
    gain.to_string().parse().unwrap_or_default()
}
