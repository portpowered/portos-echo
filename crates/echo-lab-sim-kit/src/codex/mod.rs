//! The shared Codex fixture (ADR 0057): the private root and proxy environment, the reply tone, the
//! local provider, and the playout collection that holds fake time while a reply is collected.
pub mod config;
pub mod provider;
pub mod tone;

use crate::process::Process;
use serde_json::{Value, json};

/// Hold fake time while collecting a bounded reply from external processes.
/// Process scheduling latency must not manufacture a gap in simulated audio.
///
/// # Errors
/// The bridge fails or reports anything but the run's completion and the clock receipt.
pub async fn collect_playout(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
) -> Result<Option<Value>, String> {
    collect_playout_for(bridge, clock, milliseconds, "run-1").await
}

/// [`collect_playout`] for a named run.
///
/// # Errors
/// As [`collect_playout`].
pub async fn collect_playout_for(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
    run_id: &str,
) -> Result<Option<Value>, String> {
    collect_run_playout(bridge, clock, milliseconds, run_id, false).await
}

/// [`collect_playout_for`] that may also pass over the bridge's readiness row.
///
/// # Errors
/// As [`collect_playout`].
pub async fn collect_run_playout(
    bridge: &mut Process,
    clock: &mut Value,
    milliseconds: u64,
    run_id: &str,
    allow_ready: bool,
) -> Result<Option<Value>, String> {
    bridge
        .send(&json!({"action":"advance_playout","milliseconds":milliseconds}))
        .await?;
    let mut completed = None;
    loop {
        let row = bridge.line().await?;
        match row["event"].as_str() {
            Some("bridge.run_completed") if row["run_id"] == run_id => completed = Some(row),
            Some("bridge.ready") if allow_ready => (),
            Some("bridge.clock_advanced") if row["milliseconds"] == milliseconds => {
                let previous = clock["epoch_ms"].as_u64().unwrap_or(0);
                if row["epoch_ms"].as_u64() != previous.checked_add(milliseconds) {
                    return Err("playout: clock receipt epoch mismatch".into());
                }
                if clock.is_null() {
                    *clock = json!({"pcm":[],"states":[]});
                }
                clock["epoch_ms"] = row["epoch_ms"].clone();
                collect_observations(clock, &row)?;
                return Ok(completed);
            }
            event => return Err(format!("playout: unexpected bridge clock observation {event:?}")),
        }
    }
}

/// Append one clock receipt's PCM frames and states to the stored clock.
///
/// # Errors
/// The receipt or the stored clock is malformed, or a frame names an unknown source.
pub fn collect_observations(clock: &mut Value, row: &Value) -> Result<(), String> {
    if clock["earcon_pcm"].is_null() {
        clock["earcon_pcm"] = json!([]);
    }
    let pcm = row["pcm"].as_array().ok_or("playout: missing receipt observations")?;
    for frame in pcm {
        let key = match frame["source"].as_str() {
            Some("reply") => "pcm",
            Some("earcon") => "earcon_pcm",
            Some("clip") => "clip_pcm",
            _ => return Err("playout: unknown PCM source".into()),
        };
        if key == "clip_pcm" && clock[key].is_null() {
            clock[key] = json!([]);
        }
        clock[key]
            .as_array_mut()
            .ok_or("playout: malformed stored clock")?
            .push(frame.clone());
    }
    let states = row["states"]
        .as_array()
        .ok_or("playout: missing receipt observations")?;
    clock["states"]
        .as_array_mut()
        .ok_or("playout: malformed stored clock")?
        .extend(states.iter().cloned());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playout_receipts_keep_earcon_separate_and_reject_unknown_or_missing_sources() {
        let mut clock = json!({"pcm":[],"states":[]});
        let row = json!({"pcm":[{"source":"earcon","pcm_bytes":960},
            {"source":"reply","pcm_bytes":960}],"states":[{"state":{"state":"listening"}}]});
        collect_observations(&mut clock, &row).unwrap();
        assert_eq!(clock["pcm"], json!([{"source":"reply","pcm_bytes":960}]));
        assert_eq!(clock["earcon_pcm"], json!([{"source":"earcon","pcm_bytes":960}]));
        assert_eq!(clock["states"], row["states"]);
        for source in [Value::Null, json!("unknown")] {
            let mut wrong = row.clone();
            wrong["pcm"][0]["source"] = source;
            assert_eq!(
                collect_observations(&mut clock, &wrong),
                Err("playout: unknown PCM source".into())
            );
        }
    }
}
