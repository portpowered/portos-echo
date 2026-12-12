//! Which prebuilt bridge a sim scenario runs: it reads only the scenario and the running executable.
use std::path::PathBuf;

use crate::scenario_ids;

/// # Errors
/// The fixture bridge is not built beside this executable.
pub fn bundled_bridge() -> Result<PathBuf, String> {
    prebuilt("echo-lab-sim-bridge")
}

/// # Errors
/// The scenario's prebuilt bridge is not built beside this executable.
pub fn default_bridge(scenario: &serde_json::Value) -> Result<PathBuf, String> {
    if scenario["milestone"] == "M5" || scenario["id"] == scenario_ids::ADMISSION {
        return production_bridge();
    }
    prebuilt(
        if matches!(scenario["milestone"].as_str(), Some("M1" | "M2"))
            || matches!(
                scenario["id"].as_str(),
                Some(
                    "m3-full-duplex"
                        | "m4-spoof-tool"
                        | "m6-emotion"
                        | "m7-muse"
                        | scenario_ids::AUDIO_CLIP_DUCKED
                        | scenario_ids::PHOTO_EDIT_SCREEN
                        | scenario_ids::WAKE_REMOTE_IDLE
                        | scenario_ids::WAKE_REMOTE_LIVE
                        | scenario_ids::WAKE_TIMER_DURABLE
                        | scenario_ids::WAKE_LOOP_CAPPED
                        | scenario_ids::WAKE_LOOP_ALARM
                        | scenario_ids::WAKE_LOOP_HANDBACK
                        | scenario_ids::WAKE_LOOP_VOICE_STOP
                        | scenario_ids::WAKE_LOOP_TEXT_LIVE
                        | scenario_ids::WAKE_LOOP_TEXT_DEAF
                        | scenario_ids::WAKE_WATCH_FILE
                        | scenario_ids::WAKE_PARKED_FILE
                        | scenario_ids::WAKE_PRESENCE_BACK
                        | scenario_ids::WIFI_SETTINGS
                )
            )
            || scenario["id"].as_str().is_some_and(|id| id.starts_with("session-"))
        {
            "echo-bridge"
        } else {
            "echo-lab-sim-bridge"
        },
    )
}

fn prebuilt(name: &str) -> Result<PathBuf, String> {
    let bridge = std::env::current_exe()
        .map_err(|_| "sim: cannot locate prebuilt bridge")?
        .with_file_name(name);
    // echo-bridge owns both the production bridge and the sim fixture bridge.
    if !bridge.is_file() {
        return Err(format!(
            "sim: prebuilt bridge missing at {}; run cargo build -p echo-lab -p echo-bridge --bins --locked",
            bridge.display()
        ));
    }
    Ok(bridge)
}

/// # Errors
/// The production bridge is not built beside this executable.
pub fn production_bridge() -> Result<PathBuf, String> {
    let bridge = std::env::current_exe()
        .map_err(|_| "M5: cannot locate production bridge")?
        .with_file_name("echo-bridge");
    if !bridge.is_file() {
        return Err("M5: prebuilt echo-bridge missing; run cargo build --locked -p echo-bridge --bins".into());
    }
    Ok(bridge)
}

/// M4 consumes the delivered bridge; earlier scenarios retain their helper.
/// # Errors
/// The scenario's prebuilt bridge is not built beside this executable.
pub fn scenario_bridge(scenario: &serde_json::Value) -> Result<PathBuf, String> {
    if !matches!(scenario["id"].as_str(), Some("m4-spoof-tool" | "m6-emotion")) {
        return default_bridge(scenario);
    }
    let bridge = std::env::current_exe()
        .map_err(|_| "m4: cannot locate prebuilt bridge")?
        .with_file_name("echo-bridge");
    if !bridge.is_file() {
        return Err("m4: missing prebuilt echo-bridge; run cargo build -p echo-bridge --bins --locked".into());
    }
    Ok(bridge)
}
