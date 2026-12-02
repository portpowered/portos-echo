use std::{io::Write, process::ExitCode};

use super::super::report_install;
use super::*;

#[test]
fn t3_a2_device_install_restores_absent_host_layout_on_failure() {
    for step in [Step::Layout, Step::Slots, Step::InitHook, Step::Mounts] {
        let mut fixture = Fixture::new(true);
        host_stage(&fixture);
        let before = snapshot(fixture.root.path());
        fixture.host.fail = Some(step);
        assert_eq!(fixture.call_staged(false, true), Err("seeded install failure"));
        assert_restored(&fixture, &before);
    }

    let mut fixture = Fixture::new(false);
    host_stage(&fixture);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    for path in [START, &format!("{START}/bin")] {
        let metadata = fs::metadata(fixture.path(path)).unwrap();
        assert_eq!(files::mode(&metadata), 0o755);
        OWNERS.with(|owners| assert_eq!(owners.lock().unwrap()[&metadata.ino()], (0, 0)));
    }
    assert!(!fixture.path(format!("{START}/bin/next")).exists());
    assert_eq!(
        fs::read(fixture.path(format!("{START}/bin/current"))).unwrap(),
        b"verified bridge"
    );
}

fn host_stage(fixture: &Fixture) {
    fs::rename(
        fixture.path(format!("{START}/bin/next")),
        fixture.path("data/local/stage/bin/echo-bridge"),
    )
    .unwrap();
    fs::remove_dir(fixture.path(format!("{START}/bin"))).unwrap();
    fs::remove_dir(fixture.path(START)).unwrap();
}

#[test]
fn t3_a2_device_install_rejects_untrusted_optional_config_before_effects() {
    let mut fixture = Fixture::new(false);
    host_stage(&fixture);
    let config = fixture.path("data/local/stage/examples/bridge.echo.toml");
    symlink(config, fixture.path("data/local/stage/.host-config")).unwrap();
    assert_eq!(fixture.call_staged(false, true), Err("open install file"));
    assert!(!fixture.path(START).exists());
    assert_eq!(fixture.host.calls, Vec::<String>::new());
    assert_eq!(fixture.host.mounts, (true, true));
}

#[test]
fn t3_a2_device_install_policy_digest_refusal_reports_pin() {
    let mut fixture = Fixture::new(false);
    fixture.host.verify_pinned_policy = true;
    let tool = "data/local/stage/magiskpolicy";
    let mut elf = [0; 20];
    elf[..6].copy_from_slice(b"\x7fELF\x01\x01");
    elf[18..].copy_from_slice(&40_u16.to_le_bytes());
    fixture.write(tool, &elf);
    fs::set_permissions(fixture.path(tool), fs::Permissions::from_mode(0o700)).unwrap();
    let before = snapshot(fixture.root.path());

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let exit = report_install(fixture.call(true).map(str::to_owned), &mut stdout, &mut stderr);
    let stderr = String::from_utf8(stderr).unwrap();
    let policy_calls = fixture
        .host
        .calls
        .iter()
        .filter(|call| call.as_str() == "policy")
        .count();
    let effect_calls = fixture.host.calls.len() + fixture.host.step_and_label_calls;
    let after = snapshot(fixture.root.path());

    assert_eq!(exit, ExitCode::from(1));
    assert_eq!(stdout, b"");
    assert_eq!(
        stderr,
        "echo-bridge install: magiskpolicy checksum mismatch. Expected SHA-256 \
         e5fafc1fa9486950ce9ba476f5723754d260014515ced72b4560238e6c560f3a.\n"
    );
    assert_eq!(policy_calls, 0);
    assert_eq!(effect_calls, 0);
    assert_eq!(after, before);
    writeln!(
        std::io::stdout(),
        "exit={exit:?} stdout={stdout:?} stderr={stderr:?} \
         policy_calls={policy_calls} effect_calls={effect_calls} tree_unchanged={}",
        after == before
    )
    .unwrap();
}

#[test]
fn t3_a2_device_install_preserves_existing_wake_selection_and_model() {
    let mut fixture = Fixture::new(true);
    let state = fixture.path("data/local/hassmic/state");
    fixture.write("data/local/hassmic/state/wake_word", b"alexa-en-US\n");
    fs::set_permissions(state, fs::Permissions::from_mode(0o700)).unwrap();
    let model = "data/local/hassmic/models/computer-en-US";
    fixture.write(&format!("{model}/pryon.manifest"), b"existing model manifest");
    fixture.write(&format!("{model}/computer.model"), b"existing model binary");
    assert_eq!(fixture.call(false), Ok("installed"));
    assert_eq!(
        fs::read(fixture.path("data/local/hassmic/state/wake_word")).unwrap(),
        b"alexa-en-US\n"
    );
    assert_eq!(
        fs::read(fixture.path(format!("{model}/computer.model"))).unwrap(),
        b"existing model binary"
    );
}

#[test]
fn t3_a2_device_install_recovery_uses_migrated_backup_paths() {
    let mut fixture = Fixture::new(true);
    let sets = [
        "last-good/current",
        "last-good/20231114T221320Z",
        "snapshots/before-install",
    ];
    for set in sets {
        fixture.write(
            &format!("data/local/echo-bridge/private/{set}/bridge.toml"),
            CONFIG.as_bytes(),
        );
        fixture.write(
            &format!("data/local/echo-bridge/private/{set}/preferences"),
            b"opaque saved data",
        );
    }
    assert_eq!(fixture.call(false), Ok("installed"));

    let private = fixture.path(format!("{START}/private"));
    for set in sets {
        let config = private.join(set).join("bridge.toml");
        let parsed = echo_config::BridgeConfig::load(&config).unwrap();
        assert_eq!(
            parsed.codex.binary.as_deref(),
            Some(Path::new("/data/local/echo/bin/codex-app-server"))
        );
        assert_eq!(files::mode(&fs::metadata(&config).unwrap()), 0o600);
        assert_eq!(
            fs::read(private.join(set).join("preferences")).unwrap(),
            b"opaque saved data"
        );
        let old = fixture.path(format!("data/local/echo-bridge/private/{set}/bridge.toml"));
        assert_eq!(fs::read(old).unwrap(), CONFIG.as_bytes());
    }
    let live = private.join("bridge.toml");
    fs::write(&live, "invalid config").unwrap();
    echo_bridge::bridge_state::boot(&["--config".to_owned(), live.to_str().unwrap().to_owned()]);
    assert_eq!(
        fs::read(live).unwrap(),
        fs::read(private.join("last-good/current/bridge.toml")).unwrap()
    );
}
