//! The Settings V2 voice model: GPT-Live or the Realtime API, the Realtime
//! model, voice and reasoning effort, and the camera view a realtime call sees.
use super::present;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `live` is GPT-Live in the `ChatGPT` account's voice; `realtime` is the
/// Realtime API, which camera vision needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum LiveProtocolV2 {
    #[serde(rename = "live")]
    Live,
    #[serde(rename = "realtime")]
    Realtime,
}

/// A sparse voice-model edit: only the leaves the operator changed. Every leaf
/// applies when the bridge restarts at the next idle boundary.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("minProperties" = 1))]
pub struct LivePatchV2 {
    #[schemars(with = "LiveProtocolV2")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub protocol: Option<LiveProtocolV2>,
    #[schemars(with = "String", length(min = 1, max = 64), pattern(MODEL_PATTERN))]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub realtime_model: Option<String>,
    #[schemars(with = "String", length(min = 1, max = 32), pattern(VOICE_PATTERN))]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub realtime_voice: Option<String>,
    /// How long the Realtime model reasons before it speaks.
    #[schemars(with = "String", extend("enum" = EFFORTS))]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub realtime_effort: Option<String>,
    /// `vision.stream`: send camera frames to a realtime call.
    #[schemars(with = "bool")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub vision_stream: Option<bool>,
}

const MODEL_PATTERN: &str = r"^[a-z0-9._-]+$";
const VOICE_PATTERN: &str = r"^[a-z]+$";
/// The reasoning efforts the Realtime API takes; the bridge config refuses
/// any other with a 422, as it does a model or voice it cannot name.
const EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];

/// The accepted voice model. A GPT-Live call ignores the realtime model, voice,
/// reasoning effort and camera view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveValuesV2 {
    pub protocol: LiveProtocolV2,
    pub realtime_model: String,
    pub realtime_voice: String,
    #[schemars(extend("enum" = EFFORTS))]
    pub realtime_effort: String,
    pub vision_stream: bool,
}
