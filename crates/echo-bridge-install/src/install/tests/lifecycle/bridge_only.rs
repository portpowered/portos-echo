//! T3: the bridge-only release (B1 story 003) updates over, and rolls back to,
//! a release whose matched installer also promoted `bin/codex-app-server`, and
//! a committed rotation frees that asset once no release in `bin` needs it.
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::install::transaction::lifecycle::{
    faults,
    retired::{self, BRIDGE_ONLY, RECORD},
};

const UPDATE: Action<'static> = Action::Update("/data/local/stage");

const RELEASE_A_CODEX: &[u8] = b"release A codex-app-server bytes";

fn retired_asset(fixture: &Fixture) -> PathBuf {
    fixture.path(format!("{START}/bin/codex-app-server"))
}

fn assert_retired_asset(fixture: &Fixture) {
    let path = retired_asset(fixture);
    assert_eq!(fs::read(&path).unwrap(), RELEASE_A_CODEX);
    assert_eq!(files::mode(&fs::metadata(&path).unwrap()), 0o755);
}

/// Install release A as its own installer left it: the native slots plus the
/// shared codex asset that only A's manifest listed.
pub(super) fn install_release_a(fixture: &mut Fixture, screen: &[u8]) {
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(fixture, "0.2.0", screen);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    let codex = retired_asset(fixture);
    fs::write(&codex, RELEASE_A_CODEX).unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", screen);
}

#[test]
fn t3_b1_lifecycle_update_from_codex_release_keeps_its_asset_and_rolls_back() {
    let screen_a = native::apk_signer_fixture(1, b"release A screen");
    let screen_b = native::apk_signer_fixture(1, b"release B screen");
    let mut fixture = Fixture::new(false);
    install_release_a(&mut fixture, &screen_a);
    let release_a = slot_bytes(&fixture, "current");
    let cacert = fs::read(fixture.path(format!("{START}/bin/cacert.pem"))).unwrap();

    stage_c1(&fixture, "0.2.1", &screen_b);
    let update = Action::Update("/data/local/stage");
    assert_eq!(public_action(&mut fixture, update, false), Ok("promoted 0.2.1".into()));
    assert_slot_screen(&fixture, "current", &screen_b);
    assert_eq!(slot_bytes(&fixture, "previous"), release_a);
    assert_retired_asset(&fixture);
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/cacert.pem"))).unwrap(),
        cacert
    );

    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", &screen_b);
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, false),
        Ok("promoted 0.2.0".into())
    );
    assert_eq!(slot_bytes(&fixture, "current"), release_a);
    assert_eq!(boot_links(&fixture), Some("current"));
    assert_retired_asset(&fixture);
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/cacert.pem"))).unwrap(),
        cacert
    );
}

#[test]
fn t3_b1_lifecycle_refuses_codex_member_and_changed_ca() {
    let screen = native::apk_signer_fixture(1, b"release A screen");
    let mut fixture = Fixture::new(false);
    install_release_a(&mut fixture, &screen);
    let receipt = fixture.path(format!("{START}/bin/.install/receipt.json"));
    let before = fs::read(&receipt).unwrap();
    let update = Action::Update("/data/local/stage");

    // A bundle still listing the retired member fails closed.
    stage_c1(&fixture, "0.2.1", &screen);
    fixture.write("data/local/stage/bin/codex-app-server", b"extra");
    let manifest = fixture.path("data/local/stage/MANIFEST");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let digest = files::digest(File::open(fixture.path("data/local/stage/bin/codex-app-server")).unwrap()).unwrap();
    data["files"]["bin/codex-app-server"] = digest.into();
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    assert_eq!(
        action(&mut fixture, update),
        Err("install manifest lists a retired member")
    );

    // The CA stays a shared asset: a different bundle is refused.
    stage_c1(&fixture, "0.2.1", &screen);
    fs::remove_file(fixture.path("data/local/stage/bin/codex-app-server")).unwrap();
    fixture.write("data/local/stage/bin/cacert.pem", b"other pem");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    data["files"].as_object_mut().unwrap().remove("bin/codex-app-server");
    let digest = files::digest(File::open(fixture.path("data/local/stage/bin/cacert.pem")).unwrap()).unwrap();
    data["files"]["bin/cacert.pem"] = digest.into();
    fs::write(&manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    assert_eq!(
        action(&mut fixture, update),
        Err("release changes shared A2 assets; a verified previous slot requires compatible assets")
    );
    assert_eq!(fs::read(&receipt).unwrap(), before);
    assert_retired_asset(&fixture);
}

#[test]
fn t3_b1_lifecycle_fresh_install_and_uninstall_own_the_retired_asset() {
    let mut fixture = Fixture::new(false);
    fixture.write(&format!("{START}/bin/codex-app-server"), b"foreign");
    assert_eq!(fixture.call(false), Err("conflicting install ownership"));
    fs::remove_file(retired_asset(&fixture)).unwrap();
    assert_eq!(fixture.call(false), Ok("installed"));
    fixture.write(&format!("{START}/bin/codex-app-server"), RELEASE_A_CODEX);
    assert_eq!(
        action(&mut fixture, Action::Uninstall { purge: false }),
        Ok("reboot to finish retirement".to_owned())
    );
    assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
    assert!(!retired_asset(&fixture).exists());
}

fn screen(name: &str) -> Vec<u8> {
    native::apk_signer_fixture(1, name.as_bytes())
}

fn record(fixture: &Fixture) -> PathBuf {
    fixture.path(format!("{START}/bin/.install/{RECORD}"))
}

fn running(fixture: &Fixture, name: &str) {
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", &screen(name));
}

/// Stages a bridge-only release whose executable carries `marker`, as a
/// release built from #461 on does.
fn stage_bridge_only(fixture: &Fixture, version: &str, name: &str, marker: &[u8]) {
    stage_c1(fixture, version, &screen(name));
    let bridge = fixture.path("data/local/stage/bin/echo-bridge");
    let release = crate::screen_apk::fixture_record(&screen(name));
    fs::write(&bridge, [marker, release.as_slice()].concat()).unwrap();
    let manifest = fixture.path("data/local/stage/MANIFEST");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    data["files"]["bin/echo-bridge"] = files::digest(File::open(&bridge).unwrap()).unwrap().into();
    fs::write(manifest, serde_json::to_vec(&data).unwrap()).unwrap();
}

/// Update 4 (pre-B1, with the asset) is installed, then update 5 (bridge-only
/// by the #461 refusal) updates over it: A is previous and `bin/boot`.
fn update5_over_update4() -> Fixture {
    let mut fixture = Fixture::new(false);
    install_release_a(&mut fixture, &screen("A"));
    stage_bridge_only(&fixture, "0.2.1", "B", BRIDGE_ONLY[1]);
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.1".into()));
    assert_eq!(boot_links(&fixture), Some("previous"));
    running(&fixture, "B");
    fixture
}

#[test]
fn t3_b1_retired_asset_stays_while_a_pre_b1_release_can_run_then_goes() {
    let mut fixture = update5_over_update4();
    // Keep: the rollback slot and the supervisor are update 4.
    assert_retired_asset(&fixture);
    assert!(!record(&fixture).exists());

    // The next update retains update 5; no release left needs the asset.
    stage_bridge_only(&fixture, "0.2.2", "C", BRIDGE_ONLY[0]);
    assert_eq!(public_action(&mut fixture, UPDATE, false), Ok("promoted 0.2.2".into()));
    assert_eq!(boot_links(&fixture), Some("previous"));
    assert!(!retired_asset(&fixture).exists());
    assert_eq!(
        fs::read_to_string(record(&fixture)).unwrap(),
        format!("codex-app-server={}\n", RELEASE_A_CODEX.len())
    );
    assert_eq!(files::mode(&fs::metadata(record(&fixture)).unwrap()), 0o600);
}

#[test]
fn t3_b1_retired_asset_stays_after_a_rollback_to_a_pre_b1_release() {
    let mut fixture = update5_over_update4();
    let release_a = slot_bytes(&fixture, "previous");
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, false),
        Ok("promoted 0.2.0".into())
    );
    assert_eq!(slot_bytes(&fixture, "current"), release_a);
    assert_eq!(boot_links(&fixture), Some("current"));
    assert_retired_asset(&fixture);
    assert!(!record(&fixture).exists());
}

#[test]
fn t3_b1_retired_asset_crash_before_removal_keeps_it_for_the_next_rotation() {
    let mut fixture = update5_over_update4();
    stage_bridge_only(&fixture, "0.2.2", "C", BRIDGE_ONLY[0]);
    // Five rotation fault points pass (two exchanges, two digests, the step);
    // the sixth is the removal, after the receipt committed.
    faults::seed(Some(5), true);
    let crashed = catch_unwind(AssertUnwindSafe(|| public_action(&mut fixture, UPDATE, false)));
    faults::seed(None, false);
    assert!(crashed.is_err());
    assert_retired_asset(&fixture);
    assert!(!record(&fixture).exists());
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.path(format!("{START}/bin/.install/receipt.json"))).unwrap()).unwrap();
    assert_eq!(receipt["phase"], "active");
    assert_eq!(receipt["current_release"], "0.2.2");
    assert_eq!(receipt["previous_release"], "0.2.1");
    assert_eq!(boot_links(&fixture), Some("previous"));

    // The crash skipped the resume; the next rotation (a rollback) frees it.
    let root = fixture.root.path().to_path_buf();
    fixture.host.resume(&files(&root)).unwrap();
    running(&fixture, "C");
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, false),
        Ok("promoted 0.2.1".into())
    );
    assert!(!retired_asset(&fixture).exists());
    assert_eq!(
        fs::read_to_string(record(&fixture)).unwrap(),
        format!("codex-app-server={}\n", RELEASE_A_CODEX.len())
    );
}

#[test]
fn t3_b1_retired_asset_unknown_release_counts_as_needing_it() {
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_bridge_only(&fixture, "0.2.0", "A", BRIDGE_ONLY[0]);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    let root = fixture.root.path().to_path_buf();
    let bin = fixture.path(format!("{START}/bin"));
    let files = files(&root);
    // `current` and its `boot` link carry the marker; there is no previous.
    assert!(!retired::needed(&files, &bin));

    let previous = bin.join("previous");
    let marked = [BRIDGE_ONLY[0], &b" release B"[..]].concat();
    for (case, bytes, mode) in [
        ("pre-B1 release", b"release with no marker".to_vec(), 0o755),
        ("untrusted mode", marked.clone(), 0o775),
        ("bridge-only release", marked.clone(), 0o755),
    ] {
        fs::write(&previous, &bytes).unwrap();
        fs::set_permissions(&previous, fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(retired::needed(&files, &bin), case != "bridge-only release", "{case}");
        fs::remove_file(&previous).unwrap();
    }
    symlink(bin.join("current"), &previous).unwrap();
    assert!(retired::needed(&files, &bin), "symlink");
}

#[test]
fn t3_b1_retired_asset_marker_is_found_across_read_chunks() {
    let dir = tempfile::tempdir().unwrap();
    for marker in BRIDGE_ONLY {
        for split in [1, marker.len() / 2, marker.len() - 1] {
            let path = dir.path().join("release");
            let filler = vec![b'P'; (1 << 20) - split];
            let bytes = [filler.as_slice(), marker, &b"tail"[..]].concat();
            fs::write(&path, bytes).unwrap();
            assert!(retired::bridge_only(File::open(&path).unwrap()).unwrap(), "{split}");
        }
        let near = &marker[..marker.len() - 1];
        fs::write(dir.path().join("near"), [&b"head"[..], near, &b"!"[..]].concat()).unwrap();
        assert!(!retired::bridge_only(File::open(dir.path().join("near")).unwrap()).unwrap());
    }
}
