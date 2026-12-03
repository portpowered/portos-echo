//! The `[screen]` caption leaves the Settings overlay may carry.
use crate::{CaptionReadings, ScreenConfig};
use std::collections::BTreeMap;

const SECTION: &str = "screen";

/// Sparse caption edits; both apply when the bridge restarts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SettingsScreen {
    pub captions: Option<bool>,
    pub caption_readings: Option<CaptionReadings>,
}

impl SettingsScreen {
    pub(super) fn apply_to(&self, screen: &mut ScreenConfig) {
        if let Some(captions) = self.captions {
            screen.captions = captions;
        }
        if let Some(readings) = self.caption_readings {
            screen.caption_readings = readings;
        }
    }

    pub(super) fn merge(&self, patch: &Self) -> Self {
        Self {
            captions: patch.captions.or(self.captions),
            caption_readings: patch.caption_readings.or(self.caption_readings),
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
