//! The Codex realtime protocol a call runs on, with the model, voice and
//! reasoning effort only `realtime` uses.
use crate::{BridgeConfig, ConfigError, LiveMode};

/// `live` is GPT-Live (Codex realtime v3, the account's voice); `realtime` is the
/// standard Realtime API (Codex realtime v2), which also takes image items.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveProtocol {
    #[default]
    Live,
    Realtime,
    /// GPT-Live on the public Live API (`live.live_model`), which needs
    /// `live.mode = "api_key"`.
    LiveApi,
}

impl LiveProtocol {
    /// The protocol when `live.protocol` is absent (owner, 2026-12-23): an API
    /// key calls GPT-Live on the public Live API, a `ChatGPT` sign-in the
    /// account's own voice.
    #[must_use]
    pub const fn default_for(mode: LiveMode) -> Self {
        match mode {
            LiveMode::Chatgpt => Self::Live,
            LiveMode::ApiKey => Self::LiveApi,
        }
    }

    /// The TOML spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Realtime => "realtime",
            Self::LiveApi => "live_api",
        }
    }
}

/// The `realtime` protocol's model when `live.realtime_model` is absent.
pub const REALTIME_MODEL: &str = "gpt-realtime-2.1";
/// The `realtime` protocol's voice when `live.realtime_voice` is absent.
pub const REALTIME_VOICE: &str = "marin";
/// The `realtime` protocol's reasoning effort when `live.realtime_effort` is
/// absent: the quickest to answer (owner, 2026-12-08).
pub const REALTIME_EFFORT: &str = "minimal";
/// The reasoning efforts the Realtime API takes.
const REALTIME_EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];

/// Shapes only: the app server refuses a model or voice the Realtime API lacks.
pub(crate) fn validate(config: &BridgeConfig) -> Result<(), ConfigError> {
    let model = &config.live.realtime_model;
    if model.is_empty()
        || model.len() > 64
        || !model
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.' | b'_'))
    {
        return Err(ConfigError::new(
            "live.realtime_model",
            "expected a realtime model name",
        ));
    }
    let voice = &config.live.realtime_voice;
    if voice.is_empty() || voice.len() > 32 || !voice.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Err(ConfigError::new(
            "live.realtime_voice",
            "expected a realtime voice name",
        ));
    }
    if !REALTIME_EFFORTS.contains(&config.live.realtime_effort.as_str()) {
        return Err(ConfigError::new(
            "live.realtime_effort",
            "expected minimal, low, medium, high or xhigh",
        ));
    }
    super::live_api::validate(&config.live)
}

#[cfg(test)]
mod tests {
    use super::LiveProtocol;
    use crate::BridgeConfig;

    const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");

    fn live(lines: &str) -> Result<crate::LiveConfig, String> {
        let input = EXAMPLE.replace("[live]\n", &format!("[live]\n{lines}\n"));
        BridgeConfig::from_toml_str(&input)
            .map(|config| config.live)
            .map_err(|err| err.to_string())
    }

    #[test]
    fn protocol_defaults_to_live_with_the_realtime_defaults() {
        let live = live("").unwrap();
        assert_eq!(
            (
                live.protocol,
                live.realtime_model.as_str(),
                live.realtime_voice.as_str(),
                live.realtime_effort.as_str()
            ),
            (LiveProtocol::Live, "gpt-realtime-2.1", "marin", "minimal")
        );
    }

    /// Owner, 2026-12-23: only an absent key takes the mode's default.
    #[test]
    fn an_absent_protocol_follows_the_sign_in_and_a_written_one_wins() {
        for (mode, absent) in [("chatgpt", LiveProtocol::Live), ("api_key", LiveProtocol::LiveApi)] {
            let load = |protocol: &str| {
                let lines = format!("mode = \"{mode}\"{protocol}");
                let input = EXAMPLE.replace("mode = \"chatgpt\"", &lines);
                BridgeConfig::from_toml_str(&input).unwrap().live.protocol
            };
            assert_eq!(load(""), absent, "{mode}");
            assert_eq!(load("\nprotocol = \"live\""), LiveProtocol::Live, "{mode}");
            assert_eq!(load("\nprotocol = \"realtime\""), LiveProtocol::Realtime, "{mode}");
        }
    }

    #[test]
    fn realtime_protocol_model_and_voice_decode() {
        let decoded =
            live("protocol = \"realtime\"\nrealtime_model = \"gpt-realtime-2\"\nrealtime_voice = \"cedar\"").unwrap();
        assert_eq!(
            (
                decoded.protocol,
                decoded.realtime_model.as_str(),
                decoded.realtime_voice.as_str()
            ),
            (LiveProtocol::Realtime, "gpt-realtime-2", "cedar")
        );
        assert_eq!(live("protocol = \"live\"").unwrap().protocol, LiveProtocol::Live);
        for effort in ["minimal", "low", "medium", "high", "xhigh"] {
            let decoded = live(&format!("realtime_effort = \"{effort}\"")).unwrap();
            assert_eq!(decoded.realtime_effort, effort);
        }
    }

    #[test]
    fn unknown_protocol_and_bad_shapes_are_refused_without_values() {
        for (line, error) in [
            ("protocol = \"SYNTHETIC_VALUE\"", "live.protocol: invalid type or value"),
            (
                "realtime_model = \"\"",
                "live.realtime_model: expected a realtime model name",
            ),
            (
                "realtime_model = \"Model SYNTHETIC_VALUE\"",
                "live.realtime_model: expected a realtime model name",
            ),
            (
                "realtime_voice = \"Marin\"",
                "live.realtime_voice: expected a realtime voice name",
            ),
            (
                "realtime_voice = \"\"",
                "live.realtime_voice: expected a realtime voice name",
            ),
            (
                "realtime_effort = \"Minimal\"",
                "live.realtime_effort: expected minimal, low, medium, high or xhigh",
            ),
            (
                "realtime_effort = \"none\"",
                "live.realtime_effort: expected minimal, low, medium, high or xhigh",
            ),
        ] {
            assert_eq!(live(line).unwrap_err(), error, "{line}");
        }
    }
}
