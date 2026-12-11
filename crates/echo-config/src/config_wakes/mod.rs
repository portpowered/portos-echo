//! Bounds on the bridge's wake scheduler. This configuration owns no I/O.
use crate::{ConfigError, config_decode::Fields};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WakesConfig {
    pub max_durable: u32,
    pub max_session: u32,
    pub min_period_seconds: u32,
    pub loop_max_minutes: u32,
    pub missed_grace_seconds: u32,
    pub park_max_minutes: u32,
    pub park_presence_camera: bool,
    pub motion_threshold: f64,
}

impl Default for WakesConfig {
    fn default() -> Self {
        Self {
            max_durable: 32,
            max_session: 8,
            min_period_seconds: 5,
            loop_max_minutes: 30,
            missed_grace_seconds: 300,
            park_max_minutes: 120,
            park_presence_camera: true,
            motion_threshold: 6.0,
        }
    }
}

impl WakesConfig {
    /// Local presence capture permission within the current park episode.
    #[must_use]
    pub fn park_policy(self, parked: bool, presence_armed: bool, shutter_open: Option<bool>) -> bool {
        self.park_presence_camera && parked && presence_armed && shutter_open == Some(true)
    }
}

pub(super) fn decode(value: Option<toml::de::DeValue<'_>>) -> Result<WakesConfig, ConfigError> {
    let defaults = WakesConfig::default();
    let Some(value) = value else { return Ok(defaults) };
    let mut fields = Fields::new(value, "wakes")?;
    let result = WakesConfig {
        max_durable: bounded(fields.optional("max_durable")?, "max_durable", defaults.max_durable)?,
        max_session: bounded(fields.optional("max_session")?, "max_session", defaults.max_session)?,
        min_period_seconds: bounded(
            fields.optional("min_period_seconds")?,
            "min_period_seconds",
            defaults.min_period_seconds,
        )?,
        loop_max_minutes: bounded(
            fields.optional("loop_max_minutes")?,
            "loop_max_minutes",
            defaults.loop_max_minutes,
        )?,
        missed_grace_seconds: bounded(
            fields.optional("missed_grace_seconds")?,
            "missed_grace_seconds",
            defaults.missed_grace_seconds,
        )?,
        park_max_minutes: bounded(
            fields.optional("park_max_minutes")?,
            "park_max_minutes",
            defaults.park_max_minutes,
        )?,
        park_presence_camera: fields
            .optional("park_presence_camera")?
            .unwrap_or(defaults.park_presence_camera),
        motion_threshold: fields
            .optional("motion_threshold")?
            .unwrap_or(defaults.motion_threshold),
    };
    fields.finish()?;
    if !(0.0..=255.0).contains(&result.motion_threshold) {
        return Err(ConfigError::new("wakes.motion_threshold", "must be within 0.0..=255.0"));
    }
    Ok(result)
}

fn bounded(value: Option<u32>, key: &str, default: u32) -> Result<u32, ConfigError> {
    let value = value.unwrap_or(default);
    if (1..=4 * default).contains(&value) {
        Ok(value)
    } else {
        Err(ConfigError::new(
            format!("wakes.{key}"),
            format!("must be within 1..={}", 4 * default),
        ))
    }
}

#[cfg(test)]
mod tests;
