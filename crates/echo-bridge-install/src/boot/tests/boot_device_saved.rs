//! T3: a journal entry is forgotten only once Android has saved the restored state, through the Android command
//! fixture and a fake pause that stands for the 10 s Android 7.1 takes to write it.

use std::{
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::Write as _,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::Duration,
};

use serde_json::{Value, json};

use super::boot_device_services::{actions, fixture, journal, open, original, prepare_legacy, restore, state};
use super::fixture_result;

const ADM: &str = "com.amazon.device.messaging";
const REMOTE: &str = "com.amazon.device.settings";
const UNSAVED: &str = "Android has not saved restored state";
const SERVICE: &str = "com.android.settings/com.amazon.settings.device.SettingsInitializationHelperService";

/// Each pause is logged to `pauses`, then Android writes what `device.json` holds, as it does about 10 s after a
/// change, unless the fixture's `unsaved` file holds it back.
pub(super) fn saving_pause(root: &Path) -> Box<dyn Fn(Duration)> {
    let root = root.to_path_buf();
    Box::new(move |pause| {
        let mut log = fixture_result(OpenOptions::new().create(true).append(true).open(root.join("pauses")));
        fixture_result(writeln!(log, "{}", pause.as_millis()));
        if !root.join("unsaved").exists() {
            save(&root);
        }
    })
}

/// `device.json` as Android 7.1 writes `package-restrictions.xml` and the `settings_*.xml` files.
fn save(root: &Path) {
    let device: Value = fixture_result(serde_json::from_str(&fixture_result(fs::read_to_string(
        root.join("device.json"),
    ))));
    let components = device["components"].as_object().cloned().unwrap_or_default();
    let mut xml = String::from("<?xml version='1.0' encoding='utf-8' standalone='yes' ?>\n<package-restrictions>\n");
    for (name, state) in device["packages"].as_object().into_iter().flatten() {
        let enabled = Some(state).filter(|state| *state != 0);
        let enabled = enabled.map_or(String::new(), |state| format!(" enabled=\"{state}\""));
        fixture_result(write!(xml, "  <pkg name=\"{name}\" ceDataInode=\"1\"{enabled}>"));
        for (list, wanted) in [("disabled-components", 2), ("enabled-components", 1)] {
            let items = components
                .iter()
                .filter_map(|(component, state)| Some((component.split_once('/')?, state)))
                .filter(|((package, _), state)| package == name && **state == wanted)
                .fold(String::new(), |mut items, ((_, class), _)| {
                    fixture_result(write!(items, "<item name=\"{class}\" />"));
                    items
                });
            if !items.is_empty() {
                fixture_result(write!(xml, "<{list}>{items}</{list}>"));
            }
        }
        xml.push_str("</pkg>\n");
    }
    xml.push_str("</package-restrictions>\n");
    fixture_result(fs::write(root.join("saved/package-restrictions.xml"), xml));
    for (namespace, values) in device["settings"].as_object().into_iter().flatten() {
        let mut xml = String::from("<settings version=\"131\">\n");
        for (id, (key, value)) in values.as_object().into_iter().flatten().enumerate() {
            let value = value
                .as_str()
                .unwrap_or_default()
                .replace('&', "&amp;")
                .replace('"', "&quot;");
            fixture_result(writeln!(
                xml,
                "  <setting id=\"{id}\" name=\"{key}\" value=\"{value}\" package=\"android\" />"
            ));
        }
        xml.push_str("</settings>\n");
        fixture_result(fs::write(root.join(format!("saved/settings_{namespace}.xml")), xml));
    }
}

/// The milliseconds paused so far.
fn paused(root: &Path) -> u128 {
    fs::read_to_string(root.join("pauses"))
        .unwrap_or_default()
        .lines()
        .map(|line| fixture_result(line.parse::<u128>()))
        .sum()
}

#[test]
fn boot_device_saved_keeps_a_hand_back_until_android_saves_it() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    // An earlier takeover closed ADM and the remote settings, which it now keeps by name.
    let earlier = json!({"packages": {ADM: 3, REMOTE: 3}, "settings": {}}).to_string();
    filter.write("device.json", &earlier);
    let saved = json!({ADM: "default", REMOTE: "default"});
    let before = json!({"version":1,"packages":saved,"settings":[],"wifi_diagnostics_restore_pending":true});
    filter.write("alexa.json", &before.to_string());
    fixture_result(fs::set_permissions(&device.journal, fs::Permissions::from_mode(0o600)));
    filter.write("unsaved", "");
    let mut log = Vec::new();
    prepare_legacy(&device, |stage| log.push(stage));
    assert_eq!(log, [UNSAVED, "screen APK unavailable"]);
    assert_eq!(state(&filter)["packages"], json!({ADM: 0, REMOTE: 0}));
    assert_eq!(journal(&filter)["packages"], saved);
    assert_eq!(paused(dir.path()), 15_000);

    // The Echo rebooted before Android saved them: both are disabled again, and the kept entries hand them back.
    filter.write("device.json", &earlier);
    filter.remove("unsaved");
    prepare_legacy(&open(dir.path()), |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(state(&filter)["packages"], json!({ADM: 0, REMOTE: 0}));
    assert_eq!(actions(&filter, "pm default-state --user 0 "), 4);
    assert_eq!(journal(&filter)["packages"], json!({}));
    assert_eq!(paused(dir.path()), 15_500);
}

#[test]
fn boot_device_saved_restore_keeps_entries_until_android_saves_them() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
    let closed = journal(&filter);
    assert_eq!(closed["packages"]["com.amazon.bishop"], "enabled");
    filter.write("unsaved", "");
    let mut log = Vec::new();
    assert_eq!(
        open(dir.path()).restore(|stage| log.push(stage)),
        Err("Alexa restore incomplete")
    );
    assert_eq!(log, [UNSAVED]);
    assert_eq!(state(&filter)["packages"], original()["packages"]);
    assert_eq!(journal(&filter), closed);
    assert_eq!(actions(&filter, "--ez val true"), 0);
    assert_eq!(paused(dir.path()), 15_000);

    // Android has saved it since: a restore run again forgets each entry as it finds it saved, with no wait.
    filter.remove("unsaved");
    (device.pause)(Duration::from_millis(500));
    restore(&open(dir.path()));
    assert_eq!(paused(dir.path()), 15_500);
    let empty = json!({"version":1,"packages":{},"settings":[],"wifi_diagnostics_restore_pending":false});
    assert_eq!(journal(&filter), empty);
    assert_eq!(state(&filter), original());
}

#[test]
fn boot_device_saved_keeps_a_component_whose_killed_pm_took_after_all() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    // `pm disable` hits its bound and is killed after Android took the change; the check right after still sees
    // the service in its default state.
    let disable = format!("pm disable --user 0 {SERVICE}");
    filter.write("late", &disable);
    prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(state(&filter)["components"][SERVICE], 2);
    assert_eq!(journal(&filter)["components"], json!({SERVICE: "default"}));
    assert_eq!(paused(dir.path()), 0);
    // The next takeover finds it disabled and leaves it; uninstall still turns it back on.
    prepare_legacy(&open(dir.path()), |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(actions(&filter, &disable), 1);
    restore(&open(dir.path()));
    assert_eq!(state(&filter)["components"][SERVICE], 0);
    assert_eq!(journal(&filter).get("components"), None);
}
