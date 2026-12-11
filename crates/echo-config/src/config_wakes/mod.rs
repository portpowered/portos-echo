//! Bounds on the bridge's wake scheduler. This configuration owns no I/O.
use crate::{ConfigError, config_decode::Fields};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakesConfig {
    pub max_durable: u32,
    pub max_session: u32,
    pub min_period_seconds: u32,
    pub loop_max_minutes: u32,
    pub missed_grace_seconds: u32,
}

impl Default for WakesConfig {
    fn default() -> Self {
        Self {
            max_durable: 32,
            max_session: 8,
            min_period_seconds: 5,
            loop_max_minutes: 30,
            missed_grace_seconds: 300,
        }
    }
}

pub(super) fn decode(fields: Option<Fields<'_>>) -> Result<WakesConfig, ConfigError> {
    let defaults = WakesConfig::default();
    let Some(mut fields) = fields else { return Ok(defaults) };
    let result = WakesConfig {
        max_durable: bounded(&mut fields, "max_durable", defaults.max_durable)?,
        max_session: bounded(&mut fields, "max_session", defaults.max_session)?,
        min_period_seconds: bounded(&mut fields, "min_period_seconds", defaults.min_period_seconds)?,
        loop_max_minutes: bounded(&mut fields, "loop_max_minutes", defaults.loop_max_minutes)?,
        missed_grace_seconds: bounded(&mut fields, "missed_grace_seconds", defaults.missed_grace_seconds)?,
    };
    fields.finish()?;
    Ok(result)
}

fn bounded(fields: &mut Fields<'_>, key: &str, default: u32) -> Result<u32, ConfigError> {
    let value = fields.optional(key)?.unwrap_or(default);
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
