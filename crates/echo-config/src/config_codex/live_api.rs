//! The public Live API's own leaves (`live.protocol = "live_api"`): the model,
//! the voice, how soon it answers, and which models take the camera as video.
use crate::{ConfigError, LiveConfig, LiveMode, LiveProtocol};

/// The `live_api` protocol's model when `live.live_model` is absent.
pub const LIVE_MODEL: &str = "gpt-live-1.2";
/// The `live_api` protocol's voice when `live.live_voice` is absent.
pub const LIVE_VOICE: &str = "marin";
/// The Live models known to take a video track. Any other gets audio only.
const VIDEO_MODELS: [&str; 1] = ["gpt-live-1.2"];

/// How soon a `live_api` voice answers after the user stops.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechEagerness {
    Low,
    #[default]
    Medium,
    High,
}

impl SpeechEagerness {
    /// The TOML and wire spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

impl LiveConfig {
    /// Whether the call's first offer carries the camera as a video track:
    /// the only place that knows which model takes one.
    #[must_use]
    pub fn video_uplink(&self, vision_stream: bool) -> bool {
        vision_stream && self.protocol == LiveProtocol::LiveApi && VIDEO_MODELS.contains(&self.live_model.as_str())
    }
}

/// Shapes only: the service refuses a model or voice it lacks at the call.
pub(super) fn validate(live: &LiveConfig) -> Result<(), ConfigError> {
    if live.protocol == LiveProtocol::LiveApi && live.mode != LiveMode::ApiKey {
        return Err(ConfigError::new(
            "live.protocol",
            "live_api needs live.mode = \"api_key\"",
        ));
    }
    let name = |text: &str, max: usize| {
        !text.is_empty()
            && text.len() <= max
            && text
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.' | b'_'))
    };
    if !name(&live.live_model, 64) {
        return Err(ConfigError::new("live.live_model", "expected a live model name"));
    }
    if !name(&live.live_voice, 32) {
        return Err(ConfigError::new("live.live_voice", "expected a live voice name"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::SpeechEagerness;
    use crate::{BridgeConfig, LiveProtocol};

    const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");

    fn load(lines: &str) -> Result<BridgeConfig, String> {
        let mode = EXAMPLE.replace("mode = \"chatgpt\"\n", "");
        BridgeConfig::from_toml_str(&mode.replace("[live]\n", &format!("[live]\n{lines}\n")))
            .map_err(|err| err.to_string())
    }

    #[test]
    fn live_api_decodes_with_its_defaults_and_its_own_leaves() {
        let live = load("mode = \"api_key\"\nprotocol = \"live_api\"").unwrap().live;
        assert_eq!(live.protocol, LiveProtocol::LiveApi);
        assert_eq!(live.protocol.as_str(), "live_api");
        assert_eq!(
            (
                live.live_model.as_str(),
                live.live_voice.as_str(),
                live.speech_eagerness
            ),
            ("gpt-live-1.2", "marin", SpeechEagerness::Medium)
        );
        for eagerness in [SpeechEagerness::Low, SpeechEagerness::Medium, SpeechEagerness::High] {
            let text = format!(
                "live_model = \"gpt-live-2\"\nlive_voice = \"cedar\"\nspeech_eagerness = \"{}\"",
                eagerness.as_str()
            );
            let live = load(&text).unwrap().live;
            assert_eq!(
                (
                    live.live_model.as_str(),
                    live.live_voice.as_str(),
                    live.speech_eagerness
                ),
                ("gpt-live-2", "cedar", eagerness)
            );
        }
    }

    #[test]
    fn live_api_is_refused_without_a_key_and_bad_shapes_name_no_values() {
        for (lines, error) in [
            (
                "protocol = \"live_api\"",
                "live.protocol: live_api needs live.mode = \"api_key\"",
            ),
            (
                "live_model = \"Model SYNTHETIC_VALUE\"",
                "live.live_model: expected a live model name",
            ),
            ("live_voice = \"\"", "live.live_voice: expected a live voice name"),
            (
                "speech_eagerness = \"SYNTHETIC_VALUE\"",
                "live.speech_eagerness: invalid type or value",
            ),
        ] {
            assert_eq!(load(lines).unwrap_err(), error, "{lines}");
        }
    }

    #[test]
    fn only_a_known_live_api_model_with_vision_on_offers_video() {
        let api = "mode = \"api_key\"\nprotocol = \"live_api\"";
        for (lines, vision, video) in [
            (api.to_owned(), true, true),
            (api.to_owned(), false, false),
            (format!("{api}\nlive_model = \"gpt-live-9\""), true, false),
            ("mode = \"api_key\"\nprotocol = \"realtime\"".to_owned(), true, false),
            ("protocol = \"live\"".to_owned(), true, false),
        ] {
            assert_eq!(load(&lines).unwrap().live.video_uplink(vision), video, "{lines}");
        }
    }
}
