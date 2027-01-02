//! Opt-in, revision-checked assistant configuration. Only editable base
//! instructions and the public runtime fields cross the device boundary.
use serde::{Deserialize, Deserializer, Serialize};

pub const INTERFACE: &str = "assistant-configuration";
pub const GET_INSTRUCTIONS: &str = "get-instructions";
pub const SET_INSTRUCTIONS: &str = "set-instructions";
pub const RESET_INSTRUCTIONS: &str = "reset-instructions";
pub const GET_CONFIGURATION: &str = "get-configuration";
pub const UPDATE_CONFIGURATION: &str = "update-configuration";
pub const COMMANDS: [&str; 5] = [
    GET_INSTRUCTIONS,
    SET_INSTRUCTIONS,
    RESET_INSTRUCTIONS,
    GET_CONFIGURATION,
    UPDATE_CONFIGURATION,
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Voice,
    Runner,
}

impl Target {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Runner => "runner",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GetInstructions {
    pub target: Target,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SetInstructions {
    pub target: Target,
    pub expected_revision: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResetInstructions {
    pub target: Target,
    pub expected_revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GetConfiguration {}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UpdateConfiguration {
    pub expected_revision: String,
    pub changes: RuntimePatch,
}

// A field can be absent. An explicit null is never a valid string edit.
fn present<'de, D: Deserializer<'de>>(decoder: D) -> Result<Option<String>, D::Error> {
    String::deserialize(decoder).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuntimePatch {
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub realtime_model: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub realtime_voice: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub realtime_effort: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub delegate_model: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub delegate_effort: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub delegate_speed: Option<String>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub web_search: Option<String>,
}

impl RuntimePatch {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuntimeValues {
    pub protocol: String,
    pub realtime_model: String,
    pub realtime_voice: String,
    pub realtime_effort: String,
    pub delegate_model: String,
    pub delegate_effort: String,
    pub delegate_speed: String,
    pub web_search: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Instructions {
    pub target: Target,
    pub text: String,
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Configuration {
    pub revision: String,
    pub runtime: RuntimeValues,
    pub restart_pending: bool,
}
