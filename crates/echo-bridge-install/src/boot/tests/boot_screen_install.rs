//! T3 screen APK installation and launch through the Android command fixture.

use std::{fs, io::Cursor};

use echo_boot::Result;

use super::boot_device_services::{CANDIDATE, INSTALLED, actions, fixture, prepare_legacy};
use crate::boot::device_io::DeviceIo;
use crate::screen_apk::{embedded_fixture, fixture_record, selected};

fn prepare(device: &DeviceIo) {
    let mut stages = Vec::new();
    prepare_legacy(device, |stage| stages.push(stage));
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
