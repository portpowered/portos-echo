use super::super::{Action, report_install, transaction::lifecycle::Lifecycle};
use super::*;
use echo_boot::layout;
use std::process::ExitCode;

mod bridge_only;
mod device_roles;
mod native;
mod recarry;
mod repair;
mod slot_moves;

impl Lifecycle for Fake {
    fn installed_screen_signer(&self, files: &Files<'_>) -> Result<Option<[u8; 32]>> {
        match fs::read(files.root.join("installed-screen.apk")) {
            Ok(apk) => crate::screen_apk::screen_signer(&apk).map(Some),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("read installed screen fixture"),
        }
    }

    fn park(&mut self, files: &Files<'_>) -> Result<()> {
        self.calls.push("park acknowledged".to_owned());
        if self.fail_stop {
            return Err("seeded park failure");
        }
        let run = files.path(layout::ROOT).join(layout::PRIVATE).join(layout::RUN);
        files.write(&run.join(layout::STOP), b"", super::super::files::CORE, 0o600)?;
        files.write(&run.join(layout::FINISHED), b"", super::super::files::CORE, 0o600)
    }

    fn verify_onboarding_park(&mut self, files: &Files<'_>) -> Result<()> {
        let run = files::open_dir(&files.path(layout::ROOT).join(layout::PRIVATE).join(layout::RUN))?;
        files::read_text(files::read_at(&run, Path::new(layout::FINISHED))?, 0)?;
        if self.fail_stop {
            return Err("A2 children are still active");
        }
        Ok(())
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

fn assert_public_result(result: Result<String>, code: ExitCode, stdout: &str, stderr: &str) {
    let mut actual_stdout = Vec::new();
    let mut actual_stderr = Vec::new();
    assert_eq!(report_install(result, &mut actual_stdout, &mut actual_stderr), code);
    assert_eq!(actual_stdout, stdout.as_bytes());
    assert_eq!(actual_stderr, stderr.as_bytes());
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

fn stage_c1(fixture: &Fixture, version: &str, apk: &[u8]) {
    use sha2::{Digest as _, Sha256};
    stage_upgrade(fixture, version);
    let stage = fixture.path("data/local/stage");
    let bridge = stage.join("bin/echo-bridge");
    fs::write(&bridge, crate::screen_apk::fixture_record(apk)).unwrap();
    let manifest = stage.join("MANIFEST");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    data["format"] = 2.into();
    let digest = files::hex_digest(&Sha256::digest(apk)).unwrap();
    data["components"] = serde_json::json!({"echo_screen":{"sha256":digest}});
    data["files"].as_object_mut().unwrap().remove("apk/echo-screen.apk");
    data["files"]["bin/echo-bridge"] = files::digest(File::open(bridge).unwrap()).unwrap().into();
    fs::write(manifest, serde_json::to_vec(&data).unwrap()).unwrap();
    let _ = fs::remove_file(stage.join("apk/echo-screen.apk"));
}

#[test]
fn t3_c1_lifecycle_retains_screen_with_the_previous_executable() {
    assert_screen_rotation(
        &native::apk_signer_fixture(1, b"first screen"),
        &native::apk_signer_fixture(1, b"second screen"),
        &native::apk_signer_fixture(2, b"other screen"),
    );
}

fn assert_screen_rotation(first: &[u8], second: &[u8], foreign: &[u8]) {
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(&fixture, "0.2.0", first);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    assert!(!fixture.path(format!("{START}/bin/echo-screen.apk")).exists());
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", first);
    stage_c1(&fixture, "0.2.1", second);
    let update = Action::Update("/data/local/stage");
    assert_eq!(public_action(&mut fixture, update, false), Ok("promoted 0.2.1".into()));
    assert_slot_screen(&fixture, "current", second);
    assert_slot_screen(&fixture, "previous", first);
    seed_selection(fixture.root.path(), "current", false, 0);
    stage_c1(&fixture, "0.2.2", foreign);
    assert_signer_refusal(&mut fixture, update);
    stage_c1(&fixture, "0.2.2", first);
    fixture.write("installed-screen.apk", foreign);
    assert_signer_refusal(&mut fixture, update);
    assert_signer_refusal(&mut fixture, Action::Rollback);
    fixture.write("installed-screen.apk", second);
    assert_eq!(
        public_action(&mut fixture, Action::Rollback, false),
        Ok("promoted 0.2.0".into())
    );
    assert_slot_screen(&fixture, "current", first);
}

fn assert_slot_screen(fixture: &Fixture, slot: &str, apk: &[u8]) {
    let file = File::open(fixture.path(format!("{START}/bin/{slot}"))).unwrap();
    assert_eq!(crate::screen_apk::selected(file).unwrap().unwrap(), apk);
}

fn assert_signer_refusal(fixture: &mut Fixture, action: Action<'_>) {
    let paths = [
        "current",
        "previous",
        ".install/receipt.json",
        ".install/current.sha256",
        ".install/previous.sha256",
        ".boot/selection.json",
    ]
    .map(|file| fixture.path(format!("{START}/bin/{file}")));
    let before = paths.each_ref().map(|path| fs::read(path).unwrap());
    let calls = fixture.host.calls.len();
    assert_public_result(
        public_action(fixture, action, true),
        ExitCode::FAILURE,
        "",
        "echo-bridge install: incompatible screen APK signer\n",
    );
    assert_eq!(paths.map(|path| fs::read(path).unwrap()), before);
    assert_eq!(fixture.host.calls.len(), calls);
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
    stage_upgrade(&fixture, "0.2.1"); // the update moved the staged candidate into the slots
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
    for (reboot, diagnostic) in [
        (
            false,
            "echo-bridge install: retirement pending. Reboot, then repeat the same install command.\n",
        ),
        (
            true,
            "echo-bridge install: retirement pending. After reboot, repeat the same install command.\n",
        ),
    ] {
        let mut fixture = Fixture::new(true);
        assert_eq!(fixture.call(false), Ok("installed"));
        let boot = "proc/sys/kernel/random/boot_id";
        fixture.write(boot, b"00000000-0000-0000-0000-000000000001\n");
        let purge = Action::Uninstall { purge: true };
        assert_public_result(
            public_action(&mut fixture, purge, reboot),
            ExitCode::FAILURE,
            "",
            diagnostic,
        );
        assert_eq!(
            fixture.host.calls.iter().filter(|call| *call == "reboot").count(),
            usize::from(reboot)
        );
        assert!(fixture.path(format!("{START}/private/bridge.toml")).exists());
        assert_public_result(
            public_action(&mut fixture, purge, reboot),
            ExitCode::FAILURE,
            "",
            "echo-bridge install: reboot into the restored install before finishing\n",
        );
        fixture.write(boot, b"00000000-0000-0000-0000-000000000002\n");
        assert_eq!(
            public_action(&mut fixture, Action::Uninstall { purge: false }, false),
            Err("repeat the same install command to finish retirement")
        );
        assert_public_result(
            public_action(&mut fixture, purge, reboot),
            ExitCode::SUCCESS,
            "echo-bridge install: retired\n",
            "",
        );
        check_retired_tree(&fixture, true, true);
        assert_eq!(
            fixture.host.calls.iter().filter(|call| *call == "reboot").count(),
            usize::from(reboot)
        );
    }
}

#[test]
fn t3_a2_device_lifecycle_retirement_requires_an_idle_acknowledged_onboarding_park() {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    let run = fixture.path(format!("{START}/private/run"));
    let stop = run.join(layout::STOP);
    let finished = run.join(layout::FINISHED);
    let operation = Action::Uninstall { purge: false };
    fs::write(&stop, b"").unwrap();
    let before = snapshot(fixture.root.path());
    assert_eq!(action(&mut fixture, operation), Err("open install file"));
    assert_eq!(snapshot(fixture.root.path()), before);

    fs::remove_file(&stop).unwrap();
    Lifecycle::park(&mut fixture.host, &files(fixture.root.path())).unwrap();
    let lock_path = fixture.path(format!("{START}/bin/.install/account.lock"));
    let account = File::create(lock_path).unwrap();
    account.try_lock().unwrap();
    let before = snapshot(fixture.root.path());
    assert_eq!(action(&mut fixture, operation), Err("account operation still active"));
    assert_eq!(snapshot(fixture.root.path()), before);
    drop(account);

    fixture.host.fail_stop = true;
    assert_eq!(action(&mut fixture, operation), Err("A2 children are still active"));
    assert_eq!(snapshot(fixture.root.path()), before);
    fixture.host.fail_stop = false;
    fixture.host.fail = Some(Step::InitHook);
    assert_eq!(action(&mut fixture, operation), Err("seeded install failure"));
    assert_eq!(snapshot(fixture.root.path()), before);
    assert!(stop.is_file() && finished.is_file());

    fixture.host.fail = None;
    seed_selection(fixture.root.path(), "current", false, 0);
    let before = snapshot(fixture.root.path());
    assert_eq!(action(&mut fixture, operation), Err("supervisor already parked"));
    assert_eq!(snapshot(fixture.root.path()), before);
}

#[test]
fn t3_a2_device_lifecycle_rotation_keeps_good_fallback_and_stable_boot() {
    let mut fixture = Fixture::new(false);
    assert_eq!(fixture.call(false), Ok("installed"));
    let original = slot_bytes(&fixture, "current");
    // One file per release: boot is the installed release's second link.
    assert_eq!(boot_links(&fixture), Some("current"));
    let update = Action::Update("/data/local/stage");
    seed_selection(fixture.root.path(), "current", false, 0);
    stage_upgrade(&fixture, "0.2.1");
    assert_eq!(action(&mut fixture, update), Ok("parked 0.2.1".to_owned()));
    assert_eq!(slot_bytes(&fixture, "previous"), original);
    assert_eq!(slot_bytes(&fixture, "boot"), original);
    // The supervisor stays the release that already ran, not the update.
    assert_eq!(boot_links(&fixture), Some("previous"));
    assert_eq!(slot_bytes(&fixture, "current"), b"0.2.1");
    Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
    seed_selection(fixture.root.path(), "current", false, 0);
    let before = snapshot(fixture.root.path());
    assert_eq!(action(&mut fixture, update), Ok("unchanged 0.2.1".to_owned()));
    assert_eq!(snapshot(fixture.root.path()), before);
    seed_selection(fixture.root.path(), "previous", false, 0);
    stage_upgrade(&fixture, "0.2.2");
    assert_eq!(action(&mut fixture, update), Ok("parked 0.2.2".to_owned()));
    assert_eq!(slot_bytes(&fixture, "previous"), original);
    Lifecycle::resume(&mut fixture.host, &files(fixture.root.path())).unwrap();
    rollback_returns_to_the_retained_release(&mut fixture, &original);
}

fn rollback_returns_to_the_retained_release(fixture: &mut Fixture, original: &[u8]) {
    assert_eq!(boot_links(fixture), Some("previous"));
    assert_eq!(action(fixture, Action::Rollback), Ok("parked 0.2.0".to_owned()));
    assert_eq!(slot_bytes(fixture, "current"), original);
    assert!(!fixture.path(format!("{START}/bin/previous")).exists());
    assert_eq!(boot_links(fixture), Some("current"));
}

fn slot_bytes(fixture: &Fixture, slot: &str) -> Vec<u8> {
    fs::read(fixture.path(format!("{START}/bin/{slot}"))).unwrap()
}

/// The release slot `bin/boot` is a second link to, when it is one.
fn boot_links(fixture: &Fixture) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt as _;
    let boot = fs::metadata(fixture.path(format!("{START}/bin/boot"))).unwrap();
    let found = ["current", "previous"].into_iter().find(|slot| {
        fs::metadata(fixture.path(format!("{START}/bin/{slot}")))
            .is_ok_and(|meta| meta.dev() == boot.dev() && meta.ino() == boot.ino())
    });
    assert_eq!(boot.nlink(), if found.is_some() { 2 } else { 1 });
    found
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
        legacy_config().as_bytes()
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
    if has_fork {
        assert_eq!(
            fs::read(fixture.path("system/etc/init/hassmic.rc")).unwrap(),
            LEGACY_HOOK.as_bytes()
        );
        assert_eq!(fixture.host.services["hassmic"], Service::Running);
        assert_eq!(fixture.host.services["hassmic_fw"], Service::Stopped);
    }
}
