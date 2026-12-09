//! A `realtime` call's turn detection and noise reduction: the Realtime API's
//! `audio.input.turn_detection` and `.noise_reduction`. The server alone
//! judges when the user starts speaking, and its speech start is what cuts a
//! reply (barge-in), so these decide whether speech over the Echo's own voice
//! is heard. `live` ignores them.
use crate::ConfigError;

/// `server_vad`'s activation threshold when `live.realtime_vad_threshold` is
/// absent, in hundredths.
pub const REALTIME_VAD_THRESHOLD: u8 = 50;

/// How the server finds the user's turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealtimeVad {
    /// `server_vad`: a voice activity detector at an activation threshold, in
    /// hundredths; higher needs louder speech.
    Server { threshold: u8 },
    /// `semantic_vad`: a model that judges when the user has finished.
    Semantic { eagerness: VadEagerness },
}

/// How soon `semantic_vad` ends the user's turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VadEagerness {
    Low,
    Medium,
    High,
    Auto,
}

impl VadEagerness {
    /// The Realtime API spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Auto => "auto",
        }
    }
}

/// The server's filter on the input audio before it detects speech.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoiseReduction {
    /// For a close microphone, such as a headset.
    NearField,
    /// For a microphone across the room.
    FarField,
    Off,
}

impl NoiseReduction {
    /// The Realtime API spelling; `Off` sends none.
    #[must_use]
    pub const fn as_str(self) -> Option<&'static str> {
        match self {
            Self::NearField => Some("near_field"),
            Self::FarField => Some("far_field"),
            Self::Off => None,
        }
    }
}

/// A `realtime` call's input audio settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RealtimeTurn {
    pub vad: RealtimeVad,
    pub noise_reduction: NoiseReduction,
}

/// What Codex sent before these were settable. Over the Echo's own voice,
/// `far_field`, a lower threshold, `semantic_vad` and no noise reduction
/// heard quiet speech no better (`docs/program/baselines.md`).
impl Default for RealtimeTurn {
    fn default() -> Self {
        Self {
            vad: RealtimeVad::Server {
                threshold: REALTIME_VAD_THRESHOLD,
            },
            noise_reduction: NoiseReduction::NearField,
        }
    }
}

/// `live.realtime_vad`.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VadKind {
    ServerVad,
    SemanticVad,
}

/// `live.realtime_vad`, `realtime_vad_threshold` (`server_vad`, 0 to 1),
/// `realtime_vad_eagerness` (`semantic_vad`) and `realtime_noise_reduction`,
/// as `config_decode` reads them.
pub(crate) fn realtime_turn(
    kind: Option<VadKind>,
    threshold: Option<f64>,
    eagerness: Option<VadEagerness>,
    noise_reduction: Option<NoiseReduction>,
) -> Result<RealtimeTurn, ConfigError> {
    let noise_reduction = noise_reduction.unwrap_or(RealtimeTurn::default().noise_reduction);
    let vad = match (kind.unwrap_or(VadKind::ServerVad), threshold, eagerness) {
        (VadKind::ServerVad, _, Some(_)) => {
            return Err(ConfigError::new(
                "live.realtime_vad_eagerness",
                "only semantic_vad takes an eagerness",
            ));
        }
        (VadKind::SemanticVad, Some(_), _) => {
            return Err(ConfigError::new(
                "live.realtime_vad_threshold",
                "only server_vad takes a threshold",
            ));
        }
        (VadKind::ServerVad, threshold, None) => RealtimeVad::Server {
            threshold: hundredths(threshold)?,
        },
        (VadKind::SemanticVad, None, eagerness) => RealtimeVad::Semantic {
            eagerness: eagerness.unwrap_or(VadEagerness::Auto),
        },
    };
    Ok(RealtimeTurn { vad, noise_reduction })
}

fn hundredths(threshold: Option<f64>) -> Result<u8, ConfigError> {
    let Some(threshold) = threshold else {
        return Ok(REALTIME_VAD_THRESHOLD);
    };
    (0..=100u8)
        .find(|hundredths| (f64::from(*hundredths) / 100.0 - threshold).abs() < 1e-9)
        .ok_or_else(|| ConfigError::new("live.realtime_vad_threshold", "expected 0 to 1 in hundredths"))
}

#[cfg(test)]
mod tests {
    use super::{NoiseReduction, RealtimeTurn, RealtimeVad, VadEagerness};
    use crate::BridgeConfig;

    const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");

    fn turn(lines: &str) -> Result<RealtimeTurn, String> {
        let input = EXAMPLE.replace("[live]\n", &format!("[live]\n{lines}\n"));
        BridgeConfig::from_toml_str(&input)
            .map(|config| config.live.realtime_turn)
            .map_err(|err| err.to_string())
    }

    #[test]
    fn defaults_to_server_vad_at_half_with_near_field_noise_reduction() {
        let expected = RealtimeTurn {
            vad: RealtimeVad::Server { threshold: 50 },
            noise_reduction: NoiseReduction::NearField,
        };
        assert_eq!(turn(""), Ok(expected));
    }

    #[test]
    fn each_setting_decodes() {
        let server =
            turn("realtime_vad = \"server_vad\"\nrealtime_vad_threshold = 0.35\nrealtime_noise_reduction = \"off\"");
        let expected = RealtimeTurn {
            vad: RealtimeVad::Server { threshold: 35 },
            noise_reduction: NoiseReduction::Off,
        };
        assert_eq!(server, Ok(expected));
        let semantic = turn("realtime_vad = \"semantic_vad\"\nrealtime_vad_eagerness = \"high\"");
        assert_eq!(
            semantic.map(|turn| turn.vad),
            Ok(RealtimeVad::Semantic {
                eagerness: VadEagerness::High
            })
        );
        let near = turn("realtime_noise_reduction = \"near_field\"");
        assert_eq!(near.map(|turn| turn.noise_reduction), Ok(NoiseReduction::NearField));
    }

    #[test]
    fn mismatched_and_out_of_range_settings_are_refused() {
        for (lines, error) in [
            (
                "realtime_vad_eagerness = \"low\"",
                "live.realtime_vad_eagerness: only semantic_vad takes an eagerness",
            ),
            (
                "realtime_vad = \"semantic_vad\"\nrealtime_vad_threshold = 0.5",
                "live.realtime_vad_threshold: only server_vad takes a threshold",
            ),
            (
                "realtime_vad_threshold = 1.5",
                "live.realtime_vad_threshold: expected 0 to 1 in hundredths",
            ),
            (
                "realtime_vad_threshold = 0.355",
                "live.realtime_vad_threshold: expected 0 to 1 in hundredths",
            ),
            (
                "realtime_vad = \"SYNTHETIC_VALUE\"",
                "live.realtime_vad: invalid type or value",
            ),
            (
                "realtime_noise_reduction = \"SYNTHETIC_VALUE\"",
                "live.realtime_noise_reduction: invalid type or value",
            ),
        ] {
            assert_eq!(turn(lines), Err(error.to_owned()), "{lines}");
        }
    }
}
