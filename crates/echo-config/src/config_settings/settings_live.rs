//! The voice-model leaves the Settings overlay may carry: the call's protocol,
//! the Live API voice and answering speed, the Realtime API model, voice and
//! reasoning effort, and the camera view.
use crate::{BridgeConfig, ConfigError, LiveProtocol, SpeechEagerness, config_decode::Fields};
use std::collections::BTreeMap;
use toml::de::{DeTable, DeValue};

/// Sparse voice-model edits. Each applies when the bridge restarts; the base
/// file's own validation checks the result.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SettingsLive {
    pub protocol: Option<LiveProtocol>,
    pub live_voice: Option<String>,
    pub speech_eagerness: Option<SpeechEagerness>,
    pub realtime_model: Option<String>,
    pub realtime_voice: Option<String>,
    pub realtime_effort: Option<String>,
    /// `vision.stream`; a GPT-Live call ignores it, as with the base file.
    pub vision_stream: Option<bool>,
}

impl SettingsLive {
    /// Parse a stored overlay into its `[live]` and `[vision]` tables and the rest.
    pub(super) fn split_stored(input: &str) -> Result<(DeValue<'_>, DeValue<'_>), ConfigError> {
        let table = DeTable::parse(input).map_err(|_| ConfigError::new("settings.toml", "invalid TOML syntax"))?;
        let (live, rest): (DeTable<'_>, DeTable<'_>) = table
            .into_inner()
            .into_iter()
            .partition(|(key, _)| matches!(&**key.get_ref(), "live" | "vision"));
        Ok((DeValue::Table(live), DeValue::Table(rest)))
    }

    /// Decode the tables [`Self::split_stored`] took; diagnostics name fields, never values.
    pub(super) fn decode(value: DeValue<'_>) -> Result<Self, ConfigError> {
        let mut fields = Fields::new(value, "config")?;
        let mut result = Self::default();
        if let Some(mut live) = fields.section("live")? {
            result.protocol = live.optional("protocol")?;
            result.live_voice = live.optional("live_voice")?;
            result.speech_eagerness = live.optional("speech_eagerness")?;
            result.realtime_model = live.optional("realtime_model")?;
            result.realtime_voice = live.optional("realtime_voice")?;
            result.realtime_effort = live.optional("realtime_effort")?;
            live.finish()?;
        }
        if let Some(mut vision) = fields.section("vision")? {
            result.vision_stream = vision.optional("stream")?;
            vision.finish()?;
        }
        fields.finish()?;
        Ok(result)
    }

    pub(super) fn apply_to(&self, config: &mut BridgeConfig) {
        if let Some(protocol) = self.protocol {
            config.live.protocol = protocol;
        }
        if let Some(voice) = &self.live_voice {
            config.live.live_voice.clone_from(voice);
        }
        if let Some(eagerness) = self.speech_eagerness {
            config.live.speech_eagerness = eagerness;
        }
        if let Some(model) = &self.realtime_model {
            config.live.realtime_model.clone_from(model);
        }
        if let Some(voice) = &self.realtime_voice {
            config.live.realtime_voice.clone_from(voice);
        }
        if let Some(effort) = &self.realtime_effort {
            config.live.realtime_effort.clone_from(effort);
        }
        if let Some(stream) = self.vision_stream {
            config.vision.stream = stream;
        }
    }

    pub(super) fn merge(&self, patch: &Self) -> Self {
        Self {
            protocol: patch.protocol.or(self.protocol),
            live_voice: patch.live_voice.clone().or_else(|| self.live_voice.clone()),
            speech_eagerness: patch.speech_eagerness.or(self.speech_eagerness),
            realtime_model: patch.realtime_model.clone().or_else(|| self.realtime_model.clone()),
            realtime_voice: patch.realtime_voice.clone().or_else(|| self.realtime_voice.clone()),
            realtime_effort: patch.realtime_effort.clone().or_else(|| self.realtime_effort.clone()),
            vision_stream: patch.vision_stream.or(self.vision_stream),
        }
    }

    pub(super) fn encode(&self, tables: &mut BTreeMap<&str, BTreeMap<&str, toml::Value>>) {
        let mut leaf = |table, key, value: Option<toml::Value>| {
            if let Some(value) = value {
                tables.entry(table).or_default().insert(key, value);
            }
        };
        leaf(
            "live",
            "protocol",
            self.protocol.map(|protocol| protocol.as_str().into()),
        );
        leaf("live", "live_voice", self.live_voice.clone().map(Into::into));
        leaf(
            "live",
            "speech_eagerness",
            self.speech_eagerness.map(|eagerness| eagerness.as_str().into()),
        );
        leaf("live", "realtime_model", self.realtime_model.clone().map(Into::into));
        leaf("live", "realtime_voice", self.realtime_voice.clone().map(Into::into));
        leaf("live", "realtime_effort", self.realtime_effort.clone().map(Into::into));
        leaf("vision", "stream", self.vision_stream.map(Into::into));
    }
}
