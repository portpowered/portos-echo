//! T3: the bridge-only release (B1 story 003) updates over, and rolls back to,
//! a release whose matched installer also promoted `bin/codex-app-server`.
use super::*;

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
