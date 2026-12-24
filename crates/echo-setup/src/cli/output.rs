//! Public terminal output shared with the native installer witness.
use crate::Result;
use serde_json::{Value, json};

#[must_use]
pub fn installed(command: &str, version: &str) -> Value {
    json!({"type":"result", "command":command, "ok":true, "version":version, "setup":"complete"})
}

#[must_use]
pub fn terminal_event(command: &str, result: Result<Value>) -> Value {
    result.unwrap_or_else(
        |error| json!({"type":"result", "command":command, "ok":false, "error":error.0, "fix":fix(error.0)}),
    )
}

#[must_use]
pub fn error_line(error: &str) -> String {
    format!("echo-setup: {error}. {}", fix(error))
}

#[must_use]
pub fn exit_code(event: &Value) -> i32 {
    if matches!(
        event["error"].as_str(),
        Some(
            "setup_timeout"
                | "setup_voice_unready"
                | "setup_wake_unheard"
                | "setup_call_start_failed"
                | "setup_wake_dropped"
                | "a2_boot_timeout"
                | "setup_chatgpt_timeout"
                | "setup_portos_timeout"
                | "setup_chatgpt_code_expired"
                | "setup_portos_code_expired"
        )
    ) {
        3
    } else {
        i32::from(event["ok"] != true)
    }
}

pub(crate) fn fix(error: &str) -> &'static str {
    match error {
        "adb_required" => "Install Android platform-tools or select its executable with --adb PATH.",
        "hassmic_required" => "Hassmic must already be installed; install it separately before continuing.",
        "exactly_one_device_required" | "device_selection_failed" | "device_not_ready" => {
            "Connect and authorize one device, or select a ready device with --serial."
        }
        "invalid_checksum"
        | "checksum_mismatch"
        | "invalid_bundle"
        | "manifest_mismatch"
        | "unsafe_release_archive" => "Download the release again or supply a complete verified offline bundle.",
        "https_required" => "Use an HTTPS release mirror.",
        "unsafe_archive_or_missing_device_tools" => {
            "Use a complete release and check device tar and sha256sum support."
        }
        "rollback_failed" => {
            "A verified previous release could not be restored. Run status and doctor; use a verified bundle to reinstall if needed."
        }
        "stop_failed" => "The bridge did not stop safely. Inspect status before retrying the update.",
        "start_failed" => "The installed files remain available. Run doctor to diagnose startup.",
        "screen_setup_failed" => {
            "Screen setup failed. Installed files remain. Check the device package manager and home-app state, then run install again."
        }
        "unsafe_process_user" => {
            "The running bridge identity is unsafe. Run status and doctor before retrying; no process was signalled."
        }
        "setup_cancelled" => "Setup cancelled. Installed files remain. Run install again to resume setup.",
        "setup_timeout" => "Setup timed out. Run install again to resume setup.",
        "setup_chatgpt_timeout" | "setup_chatgpt_code_expired" => {
            "ChatGPT sign-in did not complete before its deadline. Installed files remain, and the Echo screen still offers sign-in. Finish it there, or run install again for a fresh ChatGPT code."
        }
        "setup_portos_timeout" | "setup_portos_code_expired" => {
            "Port OS linking did not complete before its deadline. Installed files remain. Run install again for a fresh Port OS code."
        }
        "setup_relink_required" => "ChatGPT still requires sign-in. Run install again to resume setup.",
        "setup_kill_switch" => "The bridge kill switch is active. Inspect status before resuming setup.",
        "api_key_file_unreadable" => "Check that the --openai-api-key-file path exists and is readable.",
        "api_key_file_invalid" => {
            "Put only the OpenAI API key in the file: one line without control characters, at most 16 KiB."
        }
        "api_key_config_mode_chatgpt" => {
            "The --config file uses ChatGPT sign-in. Set [live] mode = \"api_key\" to use an API key."
        }
        "api_key_mode_required" => {
            "The installed config uses ChatGPT sign-in. Pass --config FILE with [live] mode = \"api_key\" and --force."
        }
        "api_key_path_unsupported" => {
            "Set live.credential_file to a file directly in /data/local/echo-bridge/private/, such as live.json."
        }
        "api_key_install_failed" => "The API key could not be written on the Echo. Run install again.",
        "setup_api_key_unconfirmed" => {
            "The bridge did not report API-key mode. Check the installed config, then run install again."
        }
        "setup_api_key_rejected" => {
            "The bridge could not authenticate with the API key. Run install again with --openai-api-key-file and a valid key."
        }
        "command_not_implemented" => "This installer command is still under development.",
        _ => install_fix(error),
    }
}

fn install_fix(error: &str) -> &'static str {
    match error {
        "setup_account_cancelled" => {
            "Setup was cancelled during ChatGPT sign-in, Port OS linking or the API-key check, so the Echo software stays stopped. Run install again (or the same quickstart command) to finish setup and start it."
        }
        "setup_account_unsettled" => {
            "Account cleanup could not be confirmed, so the Echo software stays stopped. Wait a minute, then run install again (or the same quickstart command) to settle it and start the Echo."
        }
        "setup_wifi_required" => {
            "The Echo cannot reach the internet. It is running its setup screen: join Wi-Fi there, or run echo-setup wifi join --ssid NAME (the password is read from stdin). Then run install again to finish."
        }
        "setup_carry_failed" => {
            "Earlier ChatGPT and Port OS sign-ins could not be carried into this release; the Echo is running. Run install again, or sign in on the Echo screen."
        }
        "setup_voice_unready" => {
            "The bridge started but did not report voice ready (bridge.ready) before the deadline, so no wake was asked for. Installed files and config remain. Run doctor, then run the same command again."
        }
        "setup_wake_unheard" => {
            "The Echo is installed and running, but no \"Computer\" was heard before the deadline. Say \"Computer\" near the Echo to check voice, or run install again to wait for it."
        }
        "update_config_requires_force" => {
            "Update keeps the installed config. Nothing changed. Add --force to replace it with --config FILE, or omit --config."
        }
        "install_config_requires_force" => {
            "The Echo already has a different config, and install keeps it. Nothing changed. Add --force to replace it with --config FILE, or omit --config."
        }
        "setup_call_start_failed" => {
            "Call startup failed after the fresh wake (call.start_failed). Run doctor and retry setup."
        }
        "setup_wake_dropped" => "The fresh wake was dropped before a reply (wake.dropped). Run doctor and retry setup.",
        "insufficient_device_space" => "Free space on /data and run install again.",
        "device_space_unverified" => "Check the selected device and /data access, then run install again.",
        "a2_lab_launcher_active" => {
            "Stop the echo-lab launcher and its FIFO holder through the owning bench session, then run install again."
        }
        "a2_lab_residue_unverified" => {
            "Have the bench coordinator verify the stop and inspect the lab ownership links. For one remaining FIFO, use setup_recover_lab_fifo from scripts/echo-install-setup.sh, then run install again."
        }
        "a2_lab_residue_unsupported" => {
            "Select a verified A2 release with lab residue support, then run install again."
        }
        "reclaim_failed" => "Inspect installer status and retry or free space manually.",
        "magiskpolicy_checksum_mismatch" => crate::install::POLICY_CHECKSUM_FIX,
        "a2_root_required" => "Select a rooted Echo Show 8 or 5 (2nd gen) with root adb.",
        "untested_board_checkers" => {
            "This Echo Show 5 1st gen (checkers) is untested and nothing was changed. Read docs/devices.md: a failed boot takeover can leave it unbootable. To try anyway, run install again with --untested-board."
        }
        "untested_board_crown" => {
            "This Echo Show 8 1st gen (crown) is untested and nothing was changed. Read docs/devices.md: a failed boot takeover can leave it unbootable. To try anyway, run install again with --untested-board."
        }
        "native_release_requires_a2" => "Use the native install path or select a verified format 1 release.",
        "native_update_requires_owner" => "Install the native release before updating, or select a format 1 release.",
        _ => a2_fix(error),
    }
}

fn a2_fix(error: &str) -> &'static str {
    match error {
        "a2_update_failed" => {
            "A2 could not promote the verified release. Check device status and the installer recovery record."
        }
        "a2_update_no_stable_release" => {
            "The Echo is still trying its current release, so no proven release can be kept as the fallback. Nothing changed. Wait until status shows the bridge running, then run update again."
        }
        "a2_update_version_not_stable" => {
            "This version is already installed but is not the stable running release, or its files differ. Nothing changed. Wait until status shows it running, or update to a newer version."
        }
        "a2_update_identical_executable" => {
            "The release's executable is identical to an installed release with a different version. Nothing changed. Use a correctly built release."
        }
        "a2_screen_signer_incompatible" => {
            "The release's screen app is signed with a different key than the installed one. Nothing changed. Use a release signed with the installed screen key."
        }
        "a2_retirement_reboot_pending" => {
            "The Echo still ran the A2 boot services after rebooting. If /system/etc/init/portos-echo.retiring exists, move it out of /system/etc/init as root. Then run the same echo-setup command again; it reboots and finishes the retirement."
        }
        "a2_owner_active" => "Roll back or uninstall the active A2 installation before selecting legacy.",
        "a2_owner_unverified" => "Inspect the A2 installer recovery record before retrying.",
        "a2_version_mismatch" => "The running or installed A2 release differs from the requested version.",
        "a2_boot_timeout" => "A2 startup timed out. Run status and doctor before resuming setup.",
        "a2_doctor_failed" => "Run doctor for the failed device checks, then run install again to resume.",
        "screen_packs_failed" | "screen_packs_refused" | "screen_packs_invalid" | "screen_packs_timeout" => {
            "The Echo did not install the release's screen packs. Run status, then run the same command again; installed packs are kept."
        }
        _ => "Check device connectivity and prerequisites, then run install again.",
    }
}
