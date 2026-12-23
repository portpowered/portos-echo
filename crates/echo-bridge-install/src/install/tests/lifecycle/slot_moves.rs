//! T3: update and rollback move releases between slots by rename and
//! rename-exchange. No release is copied, a crash at any step leaves a bootable
//! `bin/current`, and a failed step puts every name back.
use std::panic::{AssertUnwindSafe, catch_unwind};

use echo_boot::Slot;

use super::*;
use crate::install::transaction::lifecycle::faults;

const UPDATE: Action<'static> = Action::Update("/data/local/stage");
/// Fault points in an update that retains `current` over an existing
/// `previous`: two exchanges, two digest renames, the rotation step.
const UPDATE_STEPS: usize = 5;

/// The fake's warm read: the real one on a clock that never reaches the
/// deadline, recorded among the host calls when it read the whole file.
pub(super) fn warm(host: &mut Fake, path: &Path, deadline: std::time::Duration) -> u64 {
    let read = files::warm(path, deadline, || std::time::Duration::ZERO);
    let whole = fs::metadata(path).is_ok_and(|meta| meta.len() == read);
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    host.calls.push(format!("warm {name} whole={whole}"));
    read
}

pub(super) fn slot_bytes(fixture: &Fixture, slot: &str) -> Vec<u8> {
    fs::read(fixture.path(format!("{START}/bin/{slot}"))).unwrap()
}

/// The release slot `bin/boot` is a second link to, when it is one.
pub(super) fn boot_links(fixture: &Fixture) -> Option<&'static str> {
    let boot = fs::metadata(fixture.path(format!("{START}/bin/boot"))).unwrap();
    let found = ["current", "previous"].into_iter().find(|slot| {
        fs::metadata(fixture.path(format!("{START}/bin/{slot}")))
            .is_ok_and(|meta| meta.dev() == boot.dev() && meta.ino() == boot.ino())
    });
    assert_eq!(boot.nlink(), if found.is_some() { 2 } else { 1 });
    found
}

fn screen(name: &str) -> Vec<u8> {
    native::apk_signer_fixture(1, name.as_bytes())
}

fn ino(fixture: &Fixture, name: &str) -> u64 {
    fs::metadata(fixture.path(name)).unwrap().ino()
}

/// Release A installed and running, then release B updated over it, so both
/// slots hold a release and `bin/boot` links the retained one.
fn two_releases() -> Fixture {
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(&fixture, "0.2.0", &screen("A"));
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    running(&fixture, "A");
    stage_c1(&fixture, "0.2.1", &screen("B"));
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.1".into()));
    running(&fixture, "B");
    assert_eq!(boot_links(&fixture), Some("previous"));
    fixture
}

fn running(fixture: &Fixture, release: &str) {
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", &screen(release));
}

/// What `boot run` requires of a slot before it executes it.
fn bootable(fixture: &Fixture, slot: &str) -> Vec<u8> {
    let bin = fixture.path(format!("{START}/bin"));
    let meta = fs::symlink_metadata(bin.join(slot)).unwrap();
    assert!(meta.is_file(), "{slot}");
    assert_eq!(meta.mode() & 0o7022, 0, "{slot}");
    assert_eq!(meta.mode() & 0o111, 0o111, "{slot}");
    let same = |other: &str| {
        fs::symlink_metadata(bin.join(other)).is_ok_and(|link| link.dev() == meta.dev() && link.ino() == meta.ino())
    };
    assert!(layout::release_links_allowed(slot, meta.nlink(), same), "{slot}");
    fs::read(bin.join(slot)).unwrap()
}

fn release(name: &str) -> Vec<u8> {
    crate::screen_apk::fixture_record(&screen(name))
}

#[test]
fn t3_a2_rotation_crash_at_each_step_leaves_a_bootable_current() {
    for step in 0..UPDATE_STEPS {
        let mut fixture = two_releases();
        stage_c1(&fixture, "0.2.2", &screen("C"));
        faults::seed(Some(step), true);
        let crashed = catch_unwind(AssertUnwindSafe(|| public_action(&mut fixture, UPDATE, false)));
        faults::seed(None, false);
        assert!(crashed.is_err(), "step {step} did not crash");
        let current = bootable(&fixture, "current");
        assert!([release("B"), release("C")].contains(&current), "step {step}");
        let previous = bootable(&fixture, "previous");
        assert!([release("A"), release("B")].contains(&previous), "step {step}");
        assert_ne!(current, previous, "step {step}");
        // `bin/boot` is never a slot; it still holds a whole release.
        let boot = fs::read(fixture.path(format!("{START}/bin/boot"))).unwrap();
        assert!([release("A"), release("B")].contains(&boot), "step {step}");
    }
}

#[test]
fn t3_a2_rotation_restore_reverses_every_slot_move() {
    let mut fixture = two_releases();
    stage_c1(&fixture, "0.2.2", &screen("C"));
    let before = snapshot(fixture.root.path());
    let inodes = ["bin/current", "bin/previous", "bin/boot"].map(|name| ino(&fixture, &format!("{START}/{name}")));
    for step in 0..UPDATE_STEPS {
        faults::seed(Some(step), false);
        assert_eq!(
            action(&mut fixture, UPDATE),
            Err("seeded rotation fault"),
            "step {step}"
        );
        faults::seed(None, false);
        assert_eq!(snapshot(fixture.root.path()), before, "step {step}");
        let after = ["bin/current", "bin/previous", "bin/boot"].map(|name| ino(&fixture, &format!("{START}/{name}")));
        assert_eq!(after, inodes, "step {step}");
    }
    // The rollback plan: one exchange, one rename, the digests and the step.
    for step in 0..UPDATE_STEPS {
        faults::seed(Some(step), false);
        assert_eq!(
            action(&mut fixture, Action::Rollback),
            Err("seeded rotation fault"),
            "rollback {step}"
        );
        faults::seed(None, false);
        assert_eq!(snapshot(fixture.root.path()), before, "rollback {step}");
    }
}

#[test]
fn t3_a2_rotation_moves_releases_without_copies() {
    let mut fixture = two_releases();
    stage_c1(&fixture, "0.2.2", &screen("C"));
    let candidate = ino(&fixture, "data/local/stage/bin/echo-bridge");
    let old_current = ino(&fixture, &format!("{START}/bin/current"));
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.2".into()));
    assert_eq!(ino(&fixture, &format!("{START}/bin/current")), candidate);
    assert_eq!(ino(&fixture, &format!("{START}/bin/previous")), old_current);
    assert!(!fixture.path("data/local/stage/bin/echo-bridge").exists());
    assert!(!fixture.path(format!("{START}/bin/.install/rotation")).exists());
    assert_eq!(boot_links(&fixture), Some("previous"));
    assert_eq!(bootable(&fixture, "previous"), release("B"));

    running(&fixture, "C");
    let restored = ino(&fixture, &format!("{START}/bin/previous"));
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, false),
        Ok("promoted 0.2.1".into())
    );
    assert_eq!(ino(&fixture, &format!("{START}/bin/current")), restored);
    assert!(!fixture.path(format!("{START}/bin/previous")).exists());
    assert_eq!(boot_links(&fixture), Some("current"));
}

/// Init runs both A2 services from `bin/boot` and only at boot. A committed
/// update or rollback restarts each running one while parked, writer first,
/// and reads `bin/boot` and `bin/current` into the page cache before resuming;
/// a failed one restarts and reads nothing.
#[test]
fn t3_a2_rotation_restarts_the_boot_services_only_once_committed() {
    const RESTARTS: [&str; 4] = [
        "service portos_echo_fw Stopped",
        "service portos_echo_fw Running",
        "service portos_echo Stopped",
        "service portos_echo Running",
    ];
    // After the restarted supervisor, before it resumes: its launcher, then the release it runs.
    const WARM: [&str; 2] = ["warm boot whole=true", "warm current whole=true"];
    let mut fixture = two_releases();
    for name in ["portos_echo_fw", "portos_echo"] {
        fixture.host.services.insert(name, Service::Running);
    }
    stage_c1(&fixture, "0.2.2", &screen("C"));
    faults::seed(Some(0), false);
    fixture.host.calls.clear();
    assert_eq!(action(&mut fixture, UPDATE), Err("seeded rotation fault"));
    faults::seed(None, false);
    assert!(fixture.host.calls.iter().all(|call| !call.starts_with("service")));

    for (operation, version) in [(UPDATE, "0.2.2"), (Action::Rollback, "0.2.1")] {
        running(&fixture, "C");
        fixture.host.calls.clear();
        assert_eq!(
            public_action(&mut fixture, operation, false),
            Ok(format!("promoted {version}"))
        );
        let mut expected = vec!["park acknowledged"];
        expected.extend(RESTARTS);
        expected.extend(WARM);
        expected.push("resume");
        assert_eq!(fixture.host.calls, expected, "{version}");
    }

    // A service init does not run stays down.
    fixture.host.services.insert("portos_echo", Service::Stopped);
    stage_c1(&fixture, "0.2.2", &screen("C"));
    running(&fixture, "B");
    fixture.host.calls.clear();
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.2".into()));
    assert_eq!(
        fixture.host.calls,
        [
            "park acknowledged",
            RESTARTS[0],
            RESTARTS[1],
            WARM[0],
            WARM[1],
            "resume"
        ]
    );

    // Past its deadline the warm read stops at once.
    let current = fixture.path(format!("{START}/bin/current"));
    let late = std::time::Duration::from_secs(1);
    assert_eq!(files::warm(&current, late, || late), 0);
}

#[test]
fn t3_a2_update_from_update4_shaped_install_moves_the_bridge_only_release() {
    let mut fixture = Fixture::new(false);
    bridge_only::install_release_a(&mut fixture, &screen("A"));
    assert!(fixture.path(format!("{START}/bin/codex-app-server")).is_file());
    stage_c1(&fixture, "0.2.1", &screen("B"));
    assert!(!fixture.path("data/local/stage/bin/codex-app-server").exists());
    let candidate = ino(&fixture, "data/local/stage/bin/echo-bridge");
    let release_a = ino(&fixture, &format!("{START}/bin/current"));
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.1".into()));
    assert_eq!(ino(&fixture, &format!("{START}/bin/current")), candidate);
    assert_eq!(ino(&fixture, &format!("{START}/bin/previous")), release_a);
    assert_eq!(boot_links(&fixture), Some("previous"));
    // Release A still needs its asset: it stays until no slot runs A.
    assert!(fixture.path(format!("{START}/bin/codex-app-server")).is_file());
}

#[test]
fn t3_a2_update_refuses_a_candidate_that_fails_the_staged_checks() {
    let mut fixture = two_releases();
    let bin = fixture.path("data/local/stage/bin");
    let stage = bin.join("echo-bridge");
    for case in ["digest", "hard link", "symlink"] {
        for name in ["echo-bridge", "second", "real"] {
            let _ = fs::remove_file(bin.join(name));
        }
        stage_c1(&fixture, "0.2.2", &screen("C"));
        match case {
            "digest" => fs::write(&stage, b"changed after the manifest").unwrap(),
            "hard link" => fs::hard_link(&stage, bin.join("second")).unwrap(),
            _ => {
                fs::rename(&stage, bin.join("real")).unwrap();
                std::os::unix::fs::symlink(bin.join("real"), &stage).unwrap();
            }
        }
        let before = snapshot(fixture.root.path());
        assert!(action(&mut fixture, UPDATE).is_err(), "{case}");
        assert_eq!(snapshot(fixture.root.path()), before, "{case}");
        assert_eq!(bootable(&fixture, "current"), release("B"), "{case}");
        assert_eq!(bootable(&fixture, "previous"), release("A"), "{case}");
    }
}

/// Boot fell back from release B to A, or B is still on trial (an attempt open
/// within a minute of its start, or failed tries). Either way an update
/// retains A, which an update already trusted, and replaces B: refusing
/// blocked the update meant to fix B. A proven B is retained even with an
/// attempt open, as supervisors before 2026-12-23 open one at every start.
#[test]
fn t3_a2_update_retains_the_previous_release_over_one_on_trial() {
    for (selected, attempt, tries) in [
        ("current", true, 0),
        ("current", true, 2),
        ("current", false, 2),
        ("previous", false, 3),
    ] {
        let case = format!("{selected} {attempt} {tries}");
        let mut fixture = two_releases();
        stage_c1(&fixture, "0.2.2", &screen("C"));
        seed_selection(fixture.root.path(), selected, attempt, tries);
        assert_eq!(
            public_action(&mut fixture, UPDATE, false),
            Ok("promoted 0.2.2".into()),
            "{case}"
        );
        assert_eq!(bootable(&fixture, "current"), release("C"), "{case}");
        assert_eq!(bootable(&fixture, "previous"), release("A"), "{case}");
        assert_eq!(boot_links(&fixture), Some("previous"), "{case}");
        let files = files(fixture.root.path());
        let receipt = transaction::active_receipt(&files).unwrap();
        assert_eq!(receipt.current_release.as_deref(), Some("0.2.2"), "{case}");
        assert_eq!(receipt.previous_release.as_deref(), Some("0.2.0"), "{case}");
        // The journal still names B, so no slot reads as selected until the
        // supervisor resumes and journals C as current with no tries
        // (`boot_supervision_falls_back_after_three_deadlines_and_resets`).
        let current = files::digest(File::open(fixture.path(format!("{START}/bin/current"))).unwrap()).unwrap();
        assert_eq!(transaction::lifecycle::selection(&files, &current), Ok(None), "{case}");
    }

    let mut fixture = two_releases();
    stage_c1(&fixture, "0.2.2", &screen("C"));
    seed_selection(fixture.root.path(), "current", true, 0);
    let files = files(fixture.root.path());
    let b = files::digest(File::open(fixture.path(format!("{START}/bin/current"))).unwrap()).unwrap();
    assert_eq!(
        transaction::lifecycle::selection(&files, &b),
        Ok(Some((Slot::Current, false)))
    );
    fixture.write(&format!("{START}/bin/.boot/proven.sha256"), b.as_bytes());
    assert_eq!(
        transaction::lifecycle::selection(&files, &b),
        Ok(Some((Slot::Current, true)))
    );
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.2".into()));
    assert_eq!(bootable(&fixture, "previous"), release("B"));
}

/// A first install keeps no previous release. When its release never
/// stabilized, an update replaces it and retains nothing, and `bin/boot`
/// stays the supervisor that ran it rather than the candidate on trial.
#[test]
fn t3_a2_update_replaces_an_unproven_first_release_without_retaining_it() {
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(&fixture, "0.2.0", &screen("A"));
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    fixture.write("installed-screen.apk", &screen("A"));
    seed_selection(fixture.root.path(), "current", true, 2);
    stage_c1(&fixture, "0.2.1", &screen("B"));
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.1".into()));
    assert_eq!(bootable(&fixture, "current"), release("B"));
    assert!(!fixture.path(format!("{START}/bin/previous")).exists());
    assert!(!fixture.path(format!("{START}/bin/.install/previous.sha256")).exists());
    assert_eq!(boot_links(&fixture), None);
    assert_eq!(slot_bytes(&fixture, "boot"), release("A"));
    let receipt = transaction::active_receipt(&files(fixture.root.path())).unwrap();
    assert_eq!(receipt.current_release.as_deref(), Some("0.2.1"));
    assert_eq!(receipt.previous_release, None);
}
