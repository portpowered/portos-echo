//! T3 repair of an A2 release that never ran.

use std::io::Write as _;

use super::*;
use echo_contracts::a2::REPAIRABLE_HOOK_SHA256;

/// The hook every A2 release wrote before init ran `bin/boot` through the shell.
const PRIOR_HOOK: &str = concat!(
    "service portos_echo_fw /data/local/echo/bin/boot boot firewall\n",
    "    disabled\n    seclabel u:r:su:s0\non boot\n    start portos_echo_fw\n",
    "service portos_echo /data/local/echo/bin/boot boot run\n",
    "    disabled\n    seclabel u:r:su:s0\non property:sys.boot_completed=1\n    start portos_echo\n",
);
const STAGE: &str = "/data/local/stage";
const LOCK: &str = "data/local/echo/bin/.boot/supervisor.lock";

fn repair(fixture: &mut Fixture) -> Result<&'static str> {
    let files = files(fixture.root.path());
    transaction::repair::run(&files, &mut fixture.host, &files.path(STAGE))
}

/// The device as the prior release left it: installed, never stable, with
/// the boot journal and lock its failed supervisor wrote.
fn never_ran() -> Fixture {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    fixture.write("system/etc/init/portos-echo.rc", PRIOR_HOOK.as_bytes());
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write(LOCK, b"");
    fs::set_permissions(fixture.path(LOCK), fs::Permissions::from_mode(0o600)).unwrap();
    stage_upgrade(&fixture, "0.3.0");
    fixture.host.calls.clear();
    fixture
}

/// A fresh install of the same staged release on the same fork device.
fn fresh() -> Fixture {
    let mut fixture = Fixture::new(true);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_upgrade(&fixture, "0.3.0");
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    fixture
}

/// The device tree outside the stage and the supervisor's lock, by relative path.
fn device(fixture: &Fixture) -> Snapshot {
    let root = fixture.root.path();
    snapshot(root)
        .into_iter()
        .map(|(path, entry)| (path.strip_prefix(root).unwrap().to_owned(), entry))
        .filter(|(path, _)| !path.starts_with("data/local/stage") && path != Path::new(LOCK))
        .collect()
}

fn inode(fixture: &Fixture, slot: &str) -> u64 {
    fs::metadata(fixture.path(format!("{START}/bin/{slot}"))).unwrap().ino()
}

fn assert_refused(mut fixture: Fixture, error: &str) {
    let before = device(&fixture);
    assert_eq!(repair(&mut fixture), Err(error));
    assert_eq!(device(&fixture), before);
    assert_eq!(fixture.host.calls, Vec::<String>::new());
}

#[test]
fn t3_a2_device_repair_matches_a_fresh_install() {
    use sha2::{Digest as _, Sha256};
    let prior = files::hex_digest(&Sha256::digest(PRIOR_HOOK)).unwrap();
    assert_eq!(REPAIRABLE_HOOK_SHA256, [prior.as_str()]);
    let mut repaired = never_ran();
    let fresh = fresh();

    assert_eq!(repair(&mut repaired), Ok("repaired"));

    assert_eq!(repaired.host.calls, ["mount system false", "mount system true"]);
    assert_eq!(repaired.host.mounts, (true, true));
    assert_eq!(device(&repaired), device(&fresh));
    assert_eq!(inode(&repaired, "boot"), inode(&repaired, "current"));
    assert_eq!(slot_bytes(&repaired, "current"), b"0.3.0");
    assert!(!repaired.path(format!("{START}/bin/.boot/selection.json")).exists());
    // The release is ordinary from here: repeating either path changes nothing,
    // and rollback still has no retained release to return to.
    let after = snapshot(repaired.root.path());
    repaired.host.calls.clear();
    assert_eq!(repair(&mut repaired), Err("conflicting active install ownership"));
    assert_eq!(repaired.call(false), Ok("unchanged"));
    assert_eq!(snapshot(repaired.root.path()), after);
    let mut fresh = fresh;
    assert_eq!(
        public_action(&mut repaired, Action::Rollback, false),
        public_action(&mut fresh, Action::Rollback, false)
    );
    assert!(public_action(&mut repaired, Action::Rollback, false).is_err());
    writeln!(
        std::io::stdout(),
        "repaired_tree_matches_fresh=true boot_is_current=true"
    )
    .unwrap();
}

#[test]
fn t3_a2_device_repair_resumes_a_staged_repair() {
    let mut fixture = never_ran();
    fixture.host.label_failure = Some("seeded label failure");
    assert_eq!(repair(&mut fixture), Err("seeded label failure"));
    assert!(fixture.path(format!("{START}/bin/.install/repair/ready")).exists());
    assert_eq!(fixture.host.mounts, (true, true));
    // A staged repair holds off every other installer path.
    assert_eq!(
        fixture.call(false),
        Err("incomplete installer lifecycle; retain installer recovery record")
    );
    fixture.host.label_failure = None;
    assert_eq!(repair(&mut fixture), Ok("repaired"));
    assert_eq!(device(&fixture), device(&fresh()));
}

#[test]
fn t3_a2_device_repair_refuses_unknown_hook() {
    let fixture = never_ran();
    fixture.write(
        "system/etc/init/portos-echo.rc",
        format!("{PRIOR_HOOK}    oneshot\n").as_bytes(),
    );
    assert_refused(fixture, "conflicting active install ownership");
}

#[test]
fn t3_a2_device_repair_refuses_current_hook() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    stage_upgrade(&fixture, "0.3.0");
    fixture.host.calls.clear();
    assert_refused(fixture, "conflicting active install ownership");
}

#[test]
fn t3_a2_device_repair_refuses_a_release_that_ran() {
    let fixture = never_ran();
    seed_selection(fixture.root.path(), "previous", false, 0);
    assert_refused(fixture, "only a release that never ran can be repaired");

    let fixture = never_ran();
    fixture.write(&format!("{START}/bin/previous"), b"retained");
    assert_refused(fixture, "unrecorded previous release");

    let fixture = never_ran();
    let receipt = fixture.path(format!("{START}/bin/.install/receipt.json"));
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    data["previous_release"] = "0.1.0".into();
    fs::write(&receipt, serde_json::to_vec(&data).unwrap()).unwrap();
    // The ownership check requires the recorded previous release to exist.
    assert_refused(fixture, "open install file");
}

#[test]
fn t3_a2_device_repair_refuses_same_release_and_running_supervisor() {
    let fixture = never_ran();
    stage_upgrade(&fixture, "0.2.0");
    assert_refused(fixture, "repair requires a different release");

    let fixture = never_ran();
    let held = File::options().write(true).open(fixture.path(LOCK)).unwrap();
    held.try_lock().unwrap();
    assert_refused(fixture, "A2 supervisor is running");
}
