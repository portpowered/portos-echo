//! Bounds on the bridge's wake scheduler. This configuration owns no I/O.
use crate::{ConfigError, config_decode::Fields};

/// A finite JPEG luma delta in 0..=255, with exact TOML precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MotionThreshold(u64);

impl MotionThreshold {
    #[must_use]
    pub const fn value(self) -> f64 {
        f64::from_bits(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakesConfig {
    pub max_durable: u32,
    pub max_session: u32,
    pub min_period_seconds: u32,
    pub loop_max_minutes: u32,
    pub missed_grace_seconds: u32,
    pub park_max_minutes: u32,
    pub park_presence_camera: bool,
    pub motion_threshold: MotionThreshold,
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
            motion_threshold: MotionThreshold(6.0f64.to_bits()),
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
        motion_threshold: motion_threshold(fields.optional("motion_threshold")?, defaults.motion_threshold)?,
    };
    fields.finish()?;
    Ok(result)
}

fn motion_threshold(value: Option<f64>, default: MotionThreshold) -> Result<MotionThreshold, ConfigError> {
    let Some(value) = value else { return Ok(default) };
    if !(0.0..=255.0).contains(&value) {
        return Err(ConfigError::new("wakes.motion_threshold", "must be within 0.0..=255.0"));
    }
    // TOML negative zero is the same threshold as zero.
    Ok(MotionThreshold((value + 0.0).to_bits()))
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
