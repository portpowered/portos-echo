use super::*;

pub(super) fn legacy_config() -> String {
    CONFIG.replace(
        "[codex]\n",
        "[codex]\nbinary = \"/data/local/echo-bridge/codex-app-server\"\nlaunch = \"standalone\"\n",
    )
}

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
    // Host boot restores this backup without a device-local CA or an executable re-entry.
    let legacy = legacy_config().replace("ca_file = \"/data/local/echo-bridge/cacert.pem\"\n", "");
    let sets = [
        "last-good/current",
        "last-good/20231114T221320Z",
        "snapshots/before-install",
    ];
    for set in sets {
        fixture.write(
            &format!("data/local/echo-bridge/private/{set}/bridge.toml"),
            legacy.as_bytes(),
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
        let (_, warnings) = echo_config::BridgeConfig::load_with_warnings(&config).unwrap();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.to_string() == "codex.binary: deprecated and ignored")
        );
        assert!(
            fs::read_to_string(&config)
                .unwrap()
                .contains("/data/local/echo/bin/codex-app-server")
        );
        assert_eq!(files::mode(&fs::metadata(&config).unwrap()), 0o600);
        assert_eq!(
            fs::read(private.join(set).join("preferences")).unwrap(),
            b"opaque saved data"
        );
        let old = fixture.path(format!("data/local/echo-bridge/private/{set}/bridge.toml"));
        assert_eq!(fs::read(old).unwrap(), legacy.as_bytes());
    }
    let live = private.join("bridge.toml");
    fs::write(&live, "invalid config").unwrap();
    let args = ["--config".to_owned(), live.to_str().unwrap().to_owned()];
    echo_bridge_state::bridge_state::lock(&args).unwrap().reconcile(&args);
    assert_eq!(
        fs::read(live).unwrap(),
        fs::read(private.join("last-good/current/bridge.toml")).unwrap()
    );
}

#[test]
fn t3_a2_device_install_accepts_fork_wake_models_of_root_or_the_device_role() {
    use crate::install::wake::models_owner_allowed;
    // The fork's satellite leaves `models` as uid system (1000), mode 0755.
    assert!(models_owner_allowed(0, 0o755, 0));
    assert!(models_owner_allowed(1000, 0o755, 0));
    assert!(models_owner_allowed(1000, 0o700, 0));
    assert!(!models_owner_allowed(1000, 0o757, 0));
    assert!(!models_owner_allowed(0, 0o775, 0));
    assert!(!models_owner_allowed(9999, 0o755, 0));
}

#[test]
fn t3_a2_device_install_refuses_linked_or_world_writable_wake_models() {
    let mut fixture = Fixture::new(true);
    let models = fixture.path("data/local/hassmic/models");
    fixture.write("data/local/elsewhere/computer-en-US/pryon.manifest", b"model manifest");
    fs::create_dir_all(models.parent().unwrap()).unwrap();
    symlink(fixture.path("data/local/elsewhere"), &models).unwrap();
    assert_eq!(fixture.call(false), Err("untrusted A1 wake models"));
    assert!(!fixture.path(format!("{START}/bin/current")).exists());

    fs::remove_file(&models).unwrap();
    fixture.write(
        "data/local/hassmic/models/computer-en-US/pryon.manifest",
        b"model manifest",
    );
    fs::set_permissions(&models, fs::Permissions::from_mode(0o757)).unwrap();
    assert_eq!(fixture.call(false), Err("untrusted A1 wake models"));
    assert!(!fixture.path(format!("{START}/bin/current")).exists());

    fs::set_permissions(&models, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(fixture.call(false), Ok("installed"));
}
