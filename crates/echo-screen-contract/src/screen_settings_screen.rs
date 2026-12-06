//! The Settings V2 screen options: the agent's speech captions and the clock.
use super::present;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whether Chinese, Japanese and Korean captions carry ruby readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum CaptionReadingsV2 {
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "off")]
    Off,
}

/// A sparse captions edit: only the leaves the operator changed.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("minProperties" = 1))]
pub struct ScreenPatchV2 {
    #[schemars(with = "bool")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub captions: Option<bool>,
    #[schemars(with = "CaptionReadingsV2")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub caption_readings: Option<CaptionReadingsV2>,
    /// Show the clock and the date; applies at once, with no restart.
    #[schemars(with = "bool")]
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    pub clock: Option<bool>,
}

/// The accepted screen values. The captions apply when the bridge restarts,
/// the clock at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenValuesV2 {
    pub captions: bool,
    pub caption_readings: CaptionReadingsV2,
    pub clock: bool,
}
