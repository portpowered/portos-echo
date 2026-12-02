use super::super::{Action, transaction::lifecycle::Lifecycle};
use super::*;
use echo_boot::layout;

mod native;

impl Lifecycle for Fake {
    fn park(&mut self, files: &Files<'_>) -> Result<()> {
        self.calls.push("park acknowledged".to_owned());
        if self.fail_stop {
            return Err("seeded park failure");
        }
        let run = files.path(layout::ROOT).join(layout::PRIVATE).join(layout::RUN);
        files.write(&run.join(layout::STOP), b"", super::super::files::CORE, 0o600)?;
        files.write(&run.join(layout::FINISHED), b"", super::super::files::CORE, 0o600)
    }

    fn resume(&mut self, files: &Files<'_>) -> Result<()> {
        self.calls.push("resume".to_owned());
        let run = files.path(layout::ROOT).join(layout::PRIVATE).join(layout::RUN);
        files::remove(&run.join(layout::STOP))?;
        files::remove(&run.join(layout::FINISHED))
    }

    fn restore_boot_effects(&mut self, _files: &Files<'_>) -> Result<()> {
        self.calls.push("restored boot effects".to_owned());
        Ok(())
    }
}

fn files(root: &Path) -> Files<'_> {
    Files {
        root,
        root_uid: fs::metadata(root).unwrap().uid(),
        set_owner: record_owner,
    }
}

fn action(fixture: &mut Fixture, operation: Action<'_>) -> Result<String> {
    transaction::lifecycle::run(&files(fixture.root.path()), &mut fixture.host, operation)
}

fn public_action(fixture: &mut Fixture, operation: Action<'_>, reboot: bool) -> Result<String> {
    transaction::lifecycle::run_public(&files(fixture.root.path()), &mut fixture.host, operation, reboot)
}

fn seed_selection(root: &Path, selected: &str, attempt: bool, failed: u8) {
    let bin = root.join(START).join(layout::BIN);
    let digest = files::digest(File::open(bin.join(layout::CURRENT)).unwrap()).unwrap();
    fs::write(
        bin.join(layout::BOOT_STATE).join(layout::SELECTION),
        serde_json::to_vec(&serde_json::json!({
            "version": 1, "current_sha256": digest, "selected": selected,
            "failed_tries": failed, "attempt_in_progress": attempt,
        }))
        .unwrap(),
    )
    .unwrap();
}

fn stage_upgrade(fixture: &Fixture, version: &str) {
    let stage = fixture.path("data/local/stage");
    fixture.write("data/local/stage/bin/echo-bridge", version.as_bytes());
    fs::set_permissions(stage.join("bin/echo-bridge"), fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = stage.join("MANIFEST");
    let mut sums: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    sums["version"] = version.into();
    sums["files"]["bin/echo-bridge"] = files::digest(File::open(stage.join("bin/echo-bridge")).unwrap())
        .unwrap()
        .into();
    fs::write(manifest, serde_json::to_vec(&sums).unwrap()).unwrap();
}

#[test]
fn t3_a2_device_lifecycle_public_rotation_releases_park_and_honors_reboot() {
    let mut fixture = Fixture::new(false);
    assert_eq!(fixture.call(false), Ok("installed"));
    seed_selection(fixture.root.path(), "current", false, 0);
    stage_upgrade(&fixture, "0.2.1");
    let update = Action::Update("/data/local/stage");
    assert_eq!(
        public_action(&mut fixture, update, false),
        Ok("promoted 0.2.1".to_owned())
    );
    assert_eq!(fixture.host.calls.last().map(String::as_str), Some("resume"));
    assert!(!fixture.path(format!("{START}/private/run/stop")).exists());
    seed_selection(fixture.root.path(), "current", false, 0);
    let calls = fixture.host.calls.len();
    assert_eq!(
        public_action(&mut fixture, update, true),
        Ok("unchanged 0.2.1".to_owned())
    );
    assert_eq!(fixture.host.calls.len(), calls);
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, true),
        Ok("promoted 0.2.0".to_owned())
    );
    assert_eq!(
        fixture.host.calls[calls..]
            .iter()
            .rev()
            .take(2)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["reboot", "resume"]
    );
    assert!(!fixture.path(format!("{START}/private/run/stop")).exists());
}

#[test]
fn t3_a2_device_lifecycle_public_uninstall_finishes_after_reboot_with_matching_purge() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    let boot = "proc/sys/kernel/random/boot_id";
    fixture.write(boot, b"00000000-0000-0000-0000-000000000001\n");
    let purge = Action::Uninstall { purge: true };
    assert_eq!(
        public_action(&mut fixture, purge, true),
        Ok("reboot to finish retirement".to_owned())
    );
    assert_eq!(fixture.host.calls.last().map(String::as_str), Some("reboot"));
    assert!(fixture.path(format!("{START}/private/bridge.toml")).exists());
    assert_eq!(
        public_action(&mut fixture, purge, false),
        Err("reboot into the restored install before finishing")
    );
    fixture.write(boot, b"00000000-0000-0000-0000-000000000002\n");
    assert_eq!(
        public_action(&mut fixture, Action::Uninstall { purge: false }, false),
        Err("repeat the same install command to finish retirement")
    );
    assert_eq!(public_action(&mut fixture, purge, false), Ok("retired".to_owned()));
    check_retired_tree(&fixture, true, true);
}

#[test]
fn t3_a2_device_lifecycle_rotation_keeps_good_fallback_and_stable_boot() {
    let mut fixture = Fixture::new(false);
    assert_eq!(fixture.call(false), Ok("installed"));
    let original = fs::read(fixture.path(format!("{START}/bin/current"))).unwrap();
    let update = Action::Update("/data/local/stage");
    seed_selection(fixture.root.path(), "current", false, 0);
    stage_upgrade(&fixture, "0.2.1");
    assert_eq!(action(&mut fixture, update), Ok("parked 0.2.1".to_owned()));
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/previous"))).unwrap(),
        original
    );
    assert_eq!(fs::read(fixture.path(format!("{START}/bin/boot"))).unwrap(), original);
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/current"))).unwrap(),
        b"0.2.1"
    );
    Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
    seed_selection(fixture.root.path(), "current", false, 0);
    let before = snapshot(fixture.root.path());
    assert_eq!(
        action(&mut fixture, Action::Update("/data/local/stage")),
        Ok("unchanged 0.2.1".to_owned())
    );
    assert_eq!(snapshot(fixture.root.path()), before);
    seed_selection(fixture.root.path(), "previous", false, 0);
    stage_upgrade(&fixture, "0.2.2");
    assert_eq!(
        action(&mut fixture, Action::Update("/data/local/stage")),
        Ok("parked 0.2.2".to_owned())
    );
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/previous"))).unwrap(),
        original
    );
    Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
    assert_eq!(action(&mut fixture, Action::Rollback), Ok("parked 0.2.0".to_owned()));
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/current"))).unwrap(),
        original
    );
    assert!(!fixture.path(format!("{START}/bin/previous")).exists());
}

#[test]
fn t3_a2_device_lifecycle_rolls_back_seeded_failures_and_refuses_corruption() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    stage_upgrade(&fixture, "0.2.1");
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.host.fail = Some(Step::Rotation);
    let before = snapshot(fixture.root.path());
    assert_eq!(
        action(&mut fixture, Action::Update("/data/local/stage")),
        Err("seeded install failure")
    );
    assert_eq!(snapshot(fixture.root.path()), before);
    fixture.host.fail = None;
    fixture.host.fail_stop = true;
    assert_eq!(
        action(&mut fixture, Action::Update("/data/local/stage")),
        Err("seeded park failure")
    );
    assert_eq!(snapshot(fixture.root.path()), before);
    fixture.host.fail_stop = false;
    for step in [
        Step::Handback,
        Step::BootServices,
        Step::InitHook,
        Step::Policy,
        Step::Mounts,
    ] {
        fixture.host.fail = Some(step);
        assert_eq!(
            action(&mut fixture, Action::Rollback),
            Err("seeded install failure"),
            "{step:?}"
        );
        assert_eq!(snapshot(fixture.root.path()), before, "{step:?}");
    }
    fixture.write(&format!("{START}/bin/.install/receipt.json"), b"invalid receipt");
    assert_eq!(
        action(&mut fixture, Action::Uninstall { purge: true }),
        Err("invalid install receipt")
    );
    assert!(fixture.path(format!("{START}/private/bridge.toml")).is_file());
}

#[test]
fn t3_a2_device_lifecycle_fork_handback_refuses_divergence_and_preserves_config() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    fixture.write(&format!("{START}/private/preferences"), b"new private value");
    fixture.write(&format!("{START}/home/prompts/voice.md"), b"new prompt");
    fixture.write("data/local/echo-bridge/private/preferences", b"diverged");
    assert_eq!(
        action(&mut fixture, Action::Rollback),
        Err("legacy private or home data diverged; fork rollback refused")
    );
    assert!(fixture.path("system/etc/init/portos-echo.rc").exists());
    fixture.write("data/local/echo-bridge/private/preferences", b"legacy bytes");
    assert_eq!(
        action(&mut fixture, Action::Rollback),
        Ok("reboot to finish retirement".to_owned())
    );
    assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
    assert_eq!(
        fs::read(fixture.path("data/local/echo-bridge/private/preferences")).unwrap(),
        b"new private value"
    );
    assert_eq!(
        fs::read(fixture.path("data/local/echo-bridge/home/prompts/voice.md")).unwrap(),
        b"new prompt"
    );
    assert_eq!(
        fs::read(fixture.path("data/local/echo-bridge/private/bridge.toml")).unwrap(),
        CONFIG.as_bytes()
    );
    assert_eq!(
        fs::read(fixture.path("system/etc/init/hassmic.rc")).unwrap(),
        LEGACY_HOOK.as_bytes()
    );
    assert_eq!(fixture.host.services["hassmic"], Service::Running);
    assert_eq!(fixture.host.services["hassmic_fw"], Service::Stopped);
}

#[test]
fn t3_a2_device_lifecycle_uninstall_restores_before_purge() {
    for (has_fork, purge) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut fixture = Fixture::new(has_fork);
        assert_eq!(fixture.call(false), Ok("installed"));
        if !has_fork {
            assert_eq!(
                action(&mut fixture, Action::Rollback),
                Err("no verified rollback target")
            );
        }
        fixture.host.services.insert("portos_echo", Service::Running);
        assert_eq!(
            action(&mut fixture, Action::Uninstall { purge }),
            Ok("reboot to finish retirement".to_owned())
        );
        assert!(fixture.path(format!("{START}/private/bridge.toml")).exists());
        assert_eq!(
            action(&mut fixture, Action::FinishRetirement),
            Err("reboot into the restored install before finishing")
        );
        fixture.host.services.remove("portos_echo");
        assert_eq!(action(&mut fixture, Action::FinishRetirement), Ok("retired".to_owned()));
        check_retired_tree(&fixture, has_fork, purge);
    }
}

fn check_retired_tree(fixture: &Fixture, has_fork: bool, purge: bool) {
    assert_eq!(fixture.path("system/etc/init/hassmic.rc").exists(), has_fork);
    assert!(!fixture.path("system/etc/init/portos-echo.rc").exists());
    assert_eq!(
        fs::read(fixture.path("vendor/etc/selinux/precompiled_sepolicy")).unwrap(),
        b"original policy"
    );
    assert_eq!(fixture.path(format!("{START}/home")).exists(), !purge);
    assert_eq!(fixture.path(format!("{START}/private")).exists(), !purge);
    assert_eq!(
        fixture.path("data/local/echo-bridge/private/preferences").exists(),
        has_fork
    );
    assert!(!fixture.path(format!("{START}/bin/.install")).exists());
    assert!(fixture.host.calls.contains(&"restored boot effects".to_owned()));
}
