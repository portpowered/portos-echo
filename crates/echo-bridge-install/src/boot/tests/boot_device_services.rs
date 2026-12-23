//! T3 startup service effects through Android command subprocesses and the boot controller.

use std::{
    fs,
    io::Cursor,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use echo_boot::{Result, Role, Slot};
use serde_json::{Value, json};
use tokio::runtime::Builder;

use super::{fake::Fake, filter_fixture::FilterFixture, fixture_result};
use crate::boot::{Mode, device_io::DeviceIo, execute, firewall_io::FirewallIo};
use crate::screen_apk::{embedded_fixture, fixture_record, selected};

const CANDIDATE: &str = "fixture-apk:version2";
const INSTALLED: &str = "fixture-apk:version1";
const RESOLVER: &str = "[dhcp.wlan0.dns1]: [192.0.2.53]\n";
const USER_SETTING: &str = "synthetic owner setting";
const DAVS: &str = "amazon.speech.davs.davcservice";
// Kept by name: what Sidewalk and Android's own Settings need (2026-12-23).
const ADM: &str = "com.amazon.device.messaging";
const REMOTE: &str = "com.amazon.device.settings";
const LIBRARY: &str = r#"<library name="amazon.jackson-19" file="/system/priv-app/amazon.jackson19/a.apk"/>"#;

pub(super) fn fixture(root: &Path) -> (FilterFixture, DeviceIo) {
    let filter = FilterFixture::new(root);
    let program = root.join("bin/device-command");
    fixture_result(fs::write(&program, include_str!("device-command.py")));
    fixture_result(fs::set_permissions(&program, fs::Permissions::from_mode(0o700)));
    for name in ["pm", "dumpsys", "am", "settings", "hwclock"] {
        fixture_result(symlink("device-command", root.join("bin").join(name)));
    }
    filter.write("device-commands", "");
    filter.write("device.json", &original().to_string());
    fixture_result(fs::create_dir(root.join("permissions")));
    filter.write("permissions/amazon.xml", LIBRARY);
    let device = open(root);
    (filter, device)
}

fn open(root: &Path) -> DeviceIo {
    DeviceIo {
        commands: FirewallIo::fixture(root),
        runtime: fixture_result(Builder::new_current_thread().enable_all().build()),
        journal: root.join("alexa.json"),
        apk: root.join("bin/echo-screen.apk"),
        permissions: root.join("permissions"),
    }
}

fn original() -> Value {
    json!({
        // The fixed list, then apps the rule closes, keeps (persistent, name, library, framework, needed) or ignores.
        "packages": {"amazon.speech.sim": 0, "com.amazon.bishop": 1, "com.amazon.paladin": 0, "com.amazon.whad": 2,
            "com.amazon.knight.hds": 0, "com.amazon.venezia": 1, "com.amazon.imp": 0, "com.amazon.webview.chromium": 0,
            "com.amazon.dcp.contracts.library": 0, "amazon.jackson19": 0, "amazon.fireos": 0, DAVS: 0,
            ADM: 0, REMOTE: 0, "com.android.vending": 0},
        "persistent": ["amazon.speech.sim", "com.amazon.bishop", "com.amazon.imp"],
        "libraries": ["com.amazon.dcp.contracts.library"],
        "paths": {"amazon.fireos": "/system/framework/fireos-res.apk"},
        "settings": {"global": {"device_provisioned": "0", "bluetooth_on": "1", "auto_time_zone": "1"},
            "secure": {"user_setup_complete": "null"},
            "system": {"screen_off_timeout": "60000", "owner_value": USER_SETTING}}
    })
}

fn state(filter: &FilterFixture) -> Value {
    fixture_result(serde_json::from_str(&filter.read("device.json")))
}

fn actions(filter: &FilterFixture, action: &str) -> usize {
    let commands = filter.read("device-commands");
    commands.lines().filter(|line| line.contains(action)).count()
}

fn prepare(device: &DeviceIo) {
    let mut stages = Vec::new();
    prepare_legacy(device, |stage| stages.push(stage));
    assert!(stages.is_empty(), "{stages:?}");
}

fn prepare_legacy(device: &DeviceIo, mut log: impl FnMut(&'static str)) {
    if let Err(stage) = device.prepare(Ok(None), true, &mut log) {
        log(stage);
    }
}

fn restore(device: &DeviceIo) {
    let mut stages = Vec::new();
    fixture_result(device.restore(|stage| stages.push(stage)));
    assert!(stages.is_empty(), "{stages:?}");
}

#[test]
fn t3_c1_paired_screen_grants_camera_and_launches_current_embedded_apk() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    let url = echo_screen_server::page_url(
        "http://127.0.0.1:16900",
        &echo_contracts::secret::Secret::new("synthetic-pair".into()),
    )
    .unwrap();
    let mut diagnostics = Vec::new();
    for _ in 0..2 {
        device
            .prepare_paired_screen(CANDIDATE.as_bytes().to_vec(), &url, |stage| diagnostics.push(stage))
            .unwrap();
    }
    assert_eq!(diagnostics.len(), 0, "{diagnostics:?}");
    assert_eq!(filter.read("installed/base.apk"), CANDIDATE);
    assert_eq!(actions(&filter, "pm install -r"), 1);
    assert_eq!(actions(&filter, "pm grant --user 0"), 2);
    assert_eq!(actions(&filter, &format!("--es url {}", url.expose())), 2);
}

#[test]
fn boot_device_services_restore_without_journal_runs_no_android_commands() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    restore(&device);
    restore(&open(dir.path()));
    assert_eq!(filter.read("device-commands"), "");
    assert_eq!(state(&filter), original());
    assert!(!device.journal.exists());
}

#[test]
fn boot_device_services_restores_default_enabled_disabled_and_unset_values() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    for _ in 0..2 {
        prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
    }
    assert_disabled(&filter);

    let restarted = open(dir.path());
    for _ in 0..2 {
        restore(&restarted);
    }
    assert_eq!(state(&filter), original());
    assert_eq!(actions(&filter, "pm enable --user 0 com.amazon.bishop"), 1);
    assert_eq!(actions(&filter, "pm default-state --user 0 com.amazon.paladin"), 1);
    assert_eq!(actions(&filter, "settings --user 0 delete system smartconn_status"), 1);
    assert_eq!(actions(&filter, "--ez val true"), 1);
    let journal: Value = serde_json::from_str(&filter.read("alexa.json")).unwrap();
    let empty = json!({"version":1,"packages":{},"settings":[],"wifi_diagnostics_restore_pending":false});
    assert_eq!(journal, empty);
}

fn assert_disabled(filter: &FilterFixture) {
    let disabled = state(filter);
    let mut closed = original()["packages"].clone();
    for name in "com.amazon.bishop com.amazon.paladin com.amazon.knight.hds com.amazon.venezia".split(' ') {
        closed[name] = json!(3);
    }
    assert_eq!(disabled["packages"], closed);
    assert_eq!(disabled["settings"]["system"]["smartconn_status"], "enabled");
    assert_eq!(disabled["settings"]["system"]["screen_off_timeout"], "300000");
    assert_eq!(disabled["settings"]["global"]["auto_time_zone"], "1");
    assert_eq!(actions(filter, "pm disable-user"), 4);
    assert_eq!(actions(filter, "settings --user 0 put"), 5);
    assert_eq!(actions(filter, "--ez val false"), 2);
}

#[test]
fn boot_device_services_hands_back_a_journaled_persistent_speech_ui_its_davs_and_apps_kept_by_name() {
    // An earlier takeover disabled and journaled SpeechUi, the DAVS service it needs, a now persistent app, ADM
    // and the remote settings; the last two are handed back whatever SpeechUi is.
    let journaled = json!({"amazon.speech.sim":"default", DAVS:"default"});
    for (persistent, disabled, kept) in [(true, 0, json!({})), (false, 3, journaled)] {
        let dir = tempfile::tempdir().unwrap();
        let (filter, device) = fixture(dir.path());
        let flags = &["com.amazon.imp", "amazon.speech.sim"][..=usize::from(persistent)];
        let packages = json!({"amazon.speech.sim": 3, "com.amazon.imp": 3, DAVS: 3, ADM: 3, REMOTE: 3});
        let earlier = json!({"packages": packages, "persistent": flags, "settings": {}});
        filter.write("device.json", &earlier.to_string());
        let saved = json!({"amazon.speech.sim":"default", DAVS:"default", "com.amazon.imp":"enabled",
            ADM:"default", REMOTE:"default"});
        let journal = json!({"version":1,"packages":saved,"settings":[],"wifi_diagnostics_restore_pending":true});
        filter.write("alexa.json", &journal.to_string());
        fixture_result(fs::set_permissions(&device.journal, fs::Permissions::from_mode(0o600)));
        for _ in 0..2 {
            prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
        }
        let left = json!({"amazon.speech.sim": disabled, "com.amazon.imp": 1, DAVS: disabled, ADM: 0, REMOTE: 0});
        assert_eq!(state(&filter)["packages"], left);
        let handed_back = "pm default-state --user 0 "; // SpeechUi and DAVS when persistent, ADM and remote settings
        assert_eq!(actions(&filter, handed_back), 2 + 2 * usize::from(persistent));
        assert_eq!(actions(&filter, "pm disable-user"), 0);
        let saved: Value = serde_json::from_str(&filter.read("alexa.json")).unwrap();
        assert_eq!(saved["packages"], kept);
        restore(&open(dir.path()));
        let restored = json!({"amazon.speech.sim": 0, "com.amazon.imp": 1, DAVS: 0, ADM: 0, REMOTE: 0});
        assert_eq!(state(&filter)["packages"], restored);
        assert_eq!(actions(&filter, handed_back), 4);
    }
}

#[test]
fn boot_device_services_retries_failed_apply_and_restore_with_durable_original() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    filter.write("fail", "pm disable-user --user 0 com.amazon.bishop");
    let mut log = Vec::new();
    prepare_legacy(&device, |stage| log.push(stage));
    assert_eq!(log, ["change Alexa package state", "screen APK unavailable"]);
    assert_eq!(state(&filter)["packages"]["com.amazon.bishop"], 1);
    let pending: Value = serde_json::from_str(&filter.read("alexa.json")).unwrap();
    assert_eq!(pending["packages"]["com.amazon.bishop"], "enabled");

    filter.remove("fail");
    let rebooted = open(dir.path());
    prepare_legacy(&rebooted, |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(state(&filter)["packages"]["com.amazon.bishop"], 3);
    filter.write("fail", "settings --user 0 put system screen_off_timeout 60000");
    assert_eq!(rebooted.restore(|_| ()), Err("Alexa restore incomplete"));
    let pending: Value = serde_json::from_str(&filter.read("alexa.json")).unwrap();
    let setting = json!([{"namespace":"system","key":"screen_off_timeout","previous":"60000"}]);
    assert_eq!(pending["settings"], setting);
    assert_eq!(pending["packages"], json!({}));
    assert_eq!(state(&filter)["settings"]["system"]["owner_value"], USER_SETTING);
    assert_eq!(actions(&filter, "--ez val true"), 0);
    filter.remove("fail");
    restore(&open(dir.path()));
    assert_eq!(state(&filter), original());
    assert_eq!(actions(&filter, "--ez val true"), 1);
}

#[test]
fn boot_device_services_retries_pending_diagnostics_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    let configured = json!({
        "packages": {"com.amazon.whad": 2},
        "settings": {"global": {"device_provisioned": "1", "bluetooth_on": "0"},
            "secure": {"user_setup_complete": "1"},
            "system": {"screen_off_timeout": "300000", "smartconn_status": "enabled"}}
    });
    filter.write("device.json", &configured.to_string());
    prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(actions(&filter, "--ez val false"), 1);

    filter.write(
        "fail",
        "am broadcast --user 0 -a com.amazon.android.service.wifidiags.SET_ENABLEWIFIDIAGS --ez val true",
    );
    assert_eq!(device.restore(|_| ()), Err("set Echo Wi-Fi diagnostics"));
    assert_eq!(actions(&filter, "--ez val true"), 1);
    let pending: Value = serde_json::from_str(&filter.read("alexa.json")).unwrap();
    let journal = json!({"version":1,"packages":{},"settings":[],"wifi_diagnostics_restore_pending":true});
    assert_eq!(pending, journal);

    filter.remove("fail");
    restore(&open(dir.path()));
    assert_eq!(actions(&filter, "--ez val true"), 2);
    let transcript = filter.read("device-commands");
    restore(&open(dir.path()));
    assert_eq!(filter.read("device-commands"), transcript);
    assert_eq!(state(&filter), configured);
}

#[test]
fn boot_device_services_installs_only_on_difference_and_launches_available_screen() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    filter.write("bin/echo-screen.apk", INSTALLED);
    prepare(&device);
    filter.write("bin/echo-screen.apk", CANDIDATE);
    prepare(&device);
    prepare(&device);
    filter.remove("bin/echo-screen.apk");
    prepare(&device);
    assert_eq!(filter.read("installed/base.apk"), CANDIDATE);
    assert_eq!(actions(&filter, "pm install -r"), 2);
    assert_eq!(actions(&filter, "am start -W"), 4);
}

#[test]
fn boot_device_services_preserves_prior_screen_when_candidate_or_activity_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    prepare_legacy(&device, |stage| assert_eq!(stage, "screen APK unavailable"));
    assert_eq!(actions(&filter, "am start -W"), 0);
    fs::create_dir(dir.path().join("installed")).unwrap();
    filter.write("installed/base.apk", INSTALLED);
    filter.write("bin/echo-screen.apk", "corrupt");
    let mut log = Vec::new();
    prepare_legacy(&device, |stage| log.push(stage));
    filter.write("fail", "am start -W --user 0 -n org.portos.echoscreen/.MainActivity");
    prepare_legacy(&device, |stage| log.push(stage));
    assert_eq!(
        log,
        [
            "install staged screen APK",
            "launch installed screen activity",
            "install staged screen APK"
        ]
    );
    assert_eq!(filter.read("installed/base.apk"), INSTALLED);
    assert_eq!(actions(&filter, "am start -W"), 2);
}

fn embedded(device: &DeviceIo, record: Vec<u8>) -> Result<()> {
    device.prepare_screen(selected(Cursor::new(record)), |stage| unreachable!("{stage}"))
}

#[test]
fn boot_device_services_embedded_installs_missing_and_changed_once_and_launches_equal() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    let apk = embedded_fixture().unwrap_or_else(|| CANDIDATE.as_bytes().to_vec());
    filter.write("bin/echo-screen.apk", "unused legacy APK");
    for (record, install_count) in [
        (fixture_record(INSTALLED.as_bytes()), 1),
        ([vec![0; 8181], fixture_record(&apk)].concat(), 2),
        (fixture_record(&apk), 2),
    ] {
        embedded(&device, record).unwrap();
        assert_eq!(actions(&filter, "pm install -r"), install_count);
        assert!(!dir.path().join("bin/.screen-stage.apk").exists());
    }
    assert_eq!(fs::read(dir.path().join("installed/base.apk")).unwrap(), apk);
    let transcript = filter.read("device-commands");
    let operations: Vec<_> = transcript
        .lines()
        .filter(|line| line.contains("pm install -r") || line.contains("am start -W"))
        .map(|line| line.split_ascii_whitespace().nth(1).unwrap())
        .collect();
    assert_eq!(operations, ["pm", "am", "pm", "am", "am"]);
}

#[test]
fn boot_device_services_embedded_rejects_failed_install_or_launch_without_ready() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    let record = || fixture_record(CANDIDATE.as_bytes());
    filter.write("install-fails", "");
    assert_eq!(embedded(&device, record()), Err("install staged screen APK"));
    assert_eq!(actions(&filter, "am start -W"), 0);
    assert!(!dir.path().join("bin/.screen-stage.apk").exists());

    fs::create_dir(dir.path().join("installed")).unwrap();
    filter.write("installed/base.apk", INSTALLED);
    assert_eq!(embedded(&device, record()), Err("install staged screen APK"));
    assert_eq!(actions(&filter, "am start -W"), 1);
    assert_eq!(filter.read("installed/base.apk"), INSTALLED);
    assert!(!dir.path().join("bin/.screen-stage.apk").exists());

    filter.remove("install-fails");
    filter.write("install-noop", "");
    assert_eq!(embedded(&device, record()), Err("confirm installed screen APK digest"));
    assert_eq!(actions(&filter, "am start -W"), 2);
    assert_eq!(filter.read("installed/base.apk"), INSTALLED);
    filter.remove("install-noop");

    filter.write("fail", "am start -W --user 0 -n org.portos.echoscreen/.MainActivity");
    assert_eq!(embedded(&device, record()), Err("launch installed screen activity"));
    assert_eq!(actions(&filter, "pm install -r"), 4);
    assert_eq!(filter.read("installed/base.apk"), CANDIDATE);
    assert!(!dir.path().join("bin/.screen-stage.apk").exists());
}

#[test]
fn boot_device_services_embedded_rejects_corrupt_bytes_and_unreadable_package_authority() {
    let dir = tempfile::tempdir().unwrap();
    let (filter, device) = fixture(dir.path());
    fs::create_dir(dir.path().join("installed")).unwrap();
    filter.write("installed/base.apk", INSTALLED);
    let mut corrupt = fixture_record(CANDIDATE.as_bytes());
    *corrupt.last_mut().unwrap() ^= 1;
    assert_eq!(embedded(&device, corrupt), Err("verify selected screen APK digest"));
    assert_eq!(actions(&filter, "am start -W"), 1);
    filter.write("bad-path", "");
    assert_eq!(
        embedded(&device, fixture_record(CANDIDATE.as_bytes())),
        Err("locate installed screen APK")
    );
    assert_eq!(actions(&filter, "pm install -r"), 0);
    assert_eq!(actions(&filter, "am start -W"), 1);
    assert_eq!(filter.read("installed/base.apk"), INSTALLED);
}

#[test]
fn boot_device_services_reconciles_the_previous_slot_on_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let (mut timeline, device) = fixture(dir.path());
    fs::write(dir.path().join("current"), fixture_record(CANDIDATE.as_bytes())).unwrap();
    fs::write(dir.path().join("previous"), fixture_record(INSTALLED.as_bytes())).unwrap();
    timeline.events.push((100, |fixture| {
        assert_eq!(fixture.read("installed/base.apk"), CANDIDATE);
    }));
    let path = dir.path().join("selection.json");
    let mut host = Fake::new(&path, 250_000);
    host.ready_current = false;
    // One sample through the getprop fixture stands for the 1 Hz Wi-Fi sampling, whose
    // resolvers never change in this journey.
    host.steady_network = Some(device.commands.network(&device.runtime).unwrap());
    host.services = Some(device);
    host.service_timeline = Some(timeline);
    execute(Mode::Run, &mut host).unwrap();
    assert_eq!(host.journal().slot(), Slot::Previous);
    let timeline = host.service_timeline.unwrap();
    assert_eq!(timeline.read("installed/base.apk"), INSTALLED);
    assert_eq!(actions(&timeline, "pm install -r"), 2);
    assert_eq!(actions(&timeline, "am start -W"), 2);
    assert_eq!(actions(&timeline, "--ez val false"), 1);
}

#[test]
fn boot_device_services_settles_new_resolver_and_writes_rtc_on_clock_adjustment() {
    let dir = tempfile::tempdir().unwrap();
    let (mut timeline, device) = fixture(dir.path());
    timeline.write("resolvers", "");
    timeline
        .events
        .push((2000, |fixture| fixture.write("resolvers", RESOLVER)));
    let path = dir.path().join("selection.json");
    let mut host = Fake::new(&path, 21_607_200);
    host.services = Some(device);
    host.service_timeline = Some(timeline);
    host.jump = Some((7100, 21_606_900));
    execute(Mode::Run, &mut host).unwrap();
    assert_eq!(host.times(Role::Device), [0]);
    assert_eq!(host.times(Role::Core), [7000]);
    assert_eq!(host.clock_starts, [7000, 21_607_000]);
    assert_eq!(host.clock_stops, Vec::<u64>::new());
    let timeline = host.service_timeline.unwrap();
    let transcript = timeline.read("device-commands");
    let rtc_writes: Vec<_> = transcript
        .lines()
        .filter(|line| line.ends_with(" hwclock -w -u"))
        .collect();
    assert_eq!(rtc_writes, ["7100 hwclock -w -u", "21607100 hwclock -w -u"]);
    assert_eq!(state(&timeline)["settings"]["global"]["auto_time_zone"], "1");
}

#[test]
fn boot_device_services_terminates_stalled_clock_at_deadline_or_link_loss() {
    for (loss, deadline, stage) in [
        (false, 6000, "clock sync timed out"),
        (true, 2000, "clock sync lost network"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut timeline, device) = fixture(dir.path());
        if loss {
            timeline
                .events
                .push((2000, |fixture| fixture.write("sys/class/net/wlan0/carrier", "0\n")));
        }
        let path = dir.path().join("selection.json");
        let mut host = Fake::new(&path, 7500);
        host.services = Some(device);
        host.service_timeline = Some(timeline);
        host.clock_delay = None;
        host.exits.push((100, Role::Device));
        execute(Mode::Run, &mut host).unwrap();
        assert_eq!(host.times(Role::Device), [0, 3100]);
        assert_eq!(host.times(Role::Core), [0]);
        assert_eq!(host.clock_starts, [0]);
        assert_eq!(host.clock_stops, [deadline]);
        assert!(host.logs.iter().any(|line| line == stage));
        assert!(
            host.logs
                .iter()
                .all(|line| !line.contains(USER_SETTING) && !line.contains("192.0.2.53"))
        );
        let timeline = host.service_timeline.unwrap();
        assert_eq!(actions(&timeline, "hwclock"), 0);
        assert_eq!(state(&timeline)["settings"]["global"]["auto_time_zone"], "1");
        assert_eq!(state(&timeline)["settings"]["system"]["owner_value"], USER_SETTING);
    }
}

#[test]
fn boot_device_services_starts_offline_core_at_ten_seconds_and_accepts_ready() {
    let dir = tempfile::tempdir().unwrap();
    let (timeline, device) = fixture(dir.path());
    timeline.write("resolvers", "");
    let path = dir.path().join("selection.json");
    let mut host = Fake::new(&path, 70_100);
    // One sample through the getprop fixture stands for the 1 Hz Wi-Fi sampling, which
    // stays offline throughout.
    let offline = device.commands.network(&device.runtime).unwrap();
    assert_eq!(offline, Vec::<std::net::IpAddr>::new());
    host.steady_network = Some(offline);
    host.services = Some(device);
    host.service_timeline = Some(timeline);
    execute(Mode::Run, &mut host).unwrap();
    assert_eq!(host.times(Role::Device), [0]);
    assert_eq!(host.times(Role::Core), [10_000]);
    assert_eq!(host.clock_starts, Vec::<u64>::new());
    assert_eq!(host.tries, [(0, 0)]);
    assert_eq!(host.journal().slot(), Slot::Current);
    let journal: Value = serde_json::from_slice(&host.journal().encode().unwrap()).unwrap();
    assert_eq!(journal["attempt_in_progress"], false);
}
