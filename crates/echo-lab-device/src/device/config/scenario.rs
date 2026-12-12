//! Admission and honest evidence disposition for configured device journeys.
use super::super::super::{run_options::Options, run_report::Artifacts};
use serde_json::{Value, json};

/// Whether a configured device run admits the scenario's setup, budgets and injections.
///
/// # Errors
/// Returns the failure as text when the scenario names a device setup it cannot run.
pub fn admits(scenario: &Value) -> Result<bool, String> {
    if !matches!(
        scenario["id"].as_str(),
        Some("m2-live-connect" | "m4-spoof-tool" | "m5-port-os-link" | "session-two-turns" | "session-idle-timeout")
    ) {
        return Ok(false);
    }
    if !scenario["tiers"]
        .as_array()
        .is_some_and(|tiers| tiers.iter().any(|tier| tier == "T5"))
    {
        return Err("device: scenario does not admit T5".into());
    }
    super::setup::validate(scenario)?;
    if let Some(name) = scenario["budgets"]
        .as_object()
        .ok_or("device: missing budgets")?
        .keys()
        .find(|name| {
            !(super::voice::is_setting(name)
                || scenario["id"] == "m4-spoof-tool" && name.as_str() == "first_audio_after_endpoint_ms_p95")
        })
    {
        return Err(format!("device: unsupported budget {name}"));
    }
    super::voice::settings(scenario)?;
    if scenario["id"] == "m4-spoof-tool"
        && scenario["budgets"]["first_audio_after_endpoint_ms_p95"]
            .as_f64()
            .is_none_or(|value| !value.is_finite() || value < 0.0)
    {
        return Err("device: invalid M4 latency ceiling".into());
    }
    Ok(true)
}

/// Records the configured run's scenario evidence in the report.
///
/// # Errors
/// Returns the failure as text when the scenario or an observation cannot be written.
pub fn record(options: &Options, config: Option<&str>, artifacts: &mut Artifacts) -> Result<(), String> {
    if options.sim || options.bridge_config.is_none() {
        return Ok(());
    }
    if let Some(config) = config {
        super::voice::record(options, config, artifacts)?;
    }
    for path in &options.scenarios {
        let scenario = crate::lab_validate::load(path)?;
        // Admission errors still refuse; every configured run is real Live (A5).
        admits(&scenario)?;
        super::super::observations::append(
            artifacts,
            &json!({
                "event":"device.startup_mode", "step":null, "live":"real",
                "limitation":"physical proof requires coordinator T5"
            }),
        )?;
        for (index, _) in scenario["negative"]
            .as_array()
            .ok_or("device: missing negatives")?
            .iter()
            .enumerate()
        {
            artifacts.device_limits.push(format!(
                "{} negative {index}: not run at T5 (T3/T4 cover it)",
                scenario["id"].as_str().ok_or("device: missing scenario ID")?
            ));
            super::super::observations::append(
                artifacts,
                &json!({
                    "event":"device.negative", "step":null, "scenario":scenario["id"],
                    "negative_index":index, "disposition":"not run at T5 (T3/T4 cover it)"
                }),
            )?;
        }
    }
    Ok(())
}
