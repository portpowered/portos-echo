//! The `[screen]` leaves the Settings overlay may carry: the captions and the
//! clock.
use crate::{CaptionReadings, ConfigError, ScreenConfig, config_decode::Fields};
use std::collections::BTreeMap;

const SECTION: &str = "screen";

/// Sparse screen edits. The captions apply when the bridge restarts; the
/// screen shows or hides the clock at once.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SettingsScreen {
    pub captions: Option<bool>,
    pub caption_readings: Option<CaptionReadings>,
    pub clock: Option<bool>,
}

impl SettingsScreen {
    pub(super) fn decode(mut fields: Fields<'_>) -> Result<Self, ConfigError> {
        // The clock preview stored the same device zone the display uses now.
        // Accept that one obsolete value so an upgrade keeps the other settings.
        let zone: Option<String> = fields.compatibility_value("time_zone")?;
        if zone.is_some_and(|value| value != "device") {
            return Err(ConfigError::new("screen.time_zone", "invalid type or value"));
        }
        let screen = Self {
            captions: fields.optional("captions")?,
            caption_readings: fields.optional("caption_readings")?,
            clock: fields.optional("clock")?,
        };
        fields.finish()?;
        Ok(screen)
    }

    pub(super) fn apply_to(&self, screen: &mut ScreenConfig) {
        if let Some(captions) = self.captions {
            screen.captions = captions;
        }
        if let Some(readings) = self.caption_readings {
            screen.caption_readings = readings;
        }
        if let Some(clock) = self.clock {
            screen.clock = clock;
        }
    }

    pub(super) fn merge(&self, patch: &Self) -> Self {
        Self {
            captions: patch.captions.or(self.captions),
            caption_readings: patch.caption_readings.or(self.caption_readings),
            clock: patch.clock.or(self.clock),
        }
    }

    pub(super) fn encode(&self, tables: &mut BTreeMap<&str, BTreeMap<&str, toml::Value>>) {
        if let Some(captions) = self.captions {
            tables.entry(SECTION).or_default().insert("captions", captions.into());
        }
        if let Some(readings) = self.caption_readings {
            tables
                .entry(SECTION)
                .or_default()
                .insert("caption_readings", readings.as_str().into());
        }
        if let Some(clock) = self.clock {
            tables.entry(SECTION).or_default().insert("clock", clock.into());
        }
    }
}

impl CaptionReadings {
    /// The TOML spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
}
