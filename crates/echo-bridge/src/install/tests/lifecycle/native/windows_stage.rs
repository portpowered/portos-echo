use super::*;

const TRANSFER_MEMBER: &[u8] = b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\x1a\r\nB\r\n";
const TRANSFER_SHA: &str = "ba5b789a246ee1da04e195c2407f8e57b9650685b2be6b0e67180a484debe879";

fn native_bundle(fixture: &Fixture, version: &str) -> PathBuf {
    let root = bundle(fixture, version);
    stage_c1(fixture, version, &apk_signer_fixture(1, version.as_bytes()));
    let path = root.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let members = manifest["files"].as_object_mut().unwrap();
    for name in [
        "scripts/echo-install.sh",
        "scripts/echo-install-release.sh",
        "scripts/echo-install-setup.sh",
    ] {
        members.remove(name);
        fs::remove_file(root.join(name)).unwrap();
    }
    fs::write(root.join("bin/codex-app-server"), TRANSFER_MEMBER).unwrap();
    members.insert("bin/codex-app-server".to_owned(), TRANSFER_SHA.into());
    let mut encoded = serde_json::to_vec(&manifest).unwrap();
    encoded.resize(451_429, b' ');
    fs::write(path, encoded).unwrap();
    root
}

fn installed_native() -> (Fixture, service::Service) {
    let mut fixture = Fixture::new(true);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    native_bundle(&fixture, "0.2.0");
    fixture.write("data/local/stage/magiskpolicy", b"fake tool");
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    seed_selection(fixture.root.path(), "current", false, 0);
    let service = setup_service(&fixture);
    (fixture, service)
}

fn assert_clean(fixture: &Fixture) {
    assert_eq!(fs::read(fixture.path("forwards.json")).unwrap(), b"[]");
    assert!(
        fs::read_dir(fixture.path("data/local")).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("echo-setup-"))
    );
}

#[test]
#[ignore = "requires prebuilt native echo-setup and echo-setup-test-adb"]
fn t3_a2_windows_stage_update_twice_matches_linux() {
    for text_mode in [false, true] {
        let (fixture, service) = installed_native();
        if text_mode {
            fixture.write("windows-text-mode", b"");
        }
        let release = native_bundle(&fixture, "0.2.1");
        for receipt in ["parked 0.2.1", "unchanged 0.2.1"] {
            service::forward_replies(fixture.root.path(), service.screen_address, service.address).unwrap();
            let output = cli(&fixture, "update", &["--from-dir".as_ref(), release.as_os_str()]);
            assert_eq!(assert_result(&output, 0)["version"], "0.2.1");
            assert_eq!(fs::read_to_string(fixture.path("update-response")).unwrap(), receipt);
            let staged = fixture.path("received-app-server");
            assert_eq!(fs::read(&staged).unwrap(), TRANSFER_MEMBER);
            let sha = files::digest(File::open(staged).unwrap()).unwrap();
            assert_eq!(sha, TRANSFER_SHA);
            let installed = fs::read(fixture.path(format!("{START}/bin/codex-app-server"))).unwrap();
            assert_eq!(installed, TRANSFER_MEMBER);
            assert_clean(&fixture);
            writeln!(
                std::io::stdout(),
                "Update {receipt}: text_mode={text_mode} member={} sha256={sha}",
                installed.len()
            )
            .unwrap();
        }
    }
}

#[test]
#[ignore = "requires prebuilt native echo-setup and echo-setup-test-adb"]
fn t3_a2_windows_stage_refuses_unsafe_or_corrupt_input() {
    let (fixture, _service) = installed_native();
    fixture.write("windows-text-mode", b"");
    let release = native_bundle(&fixture, "0.2.1");
    let retained = ["bin/current", "bin/.install/receipt.json", "bin/codex-app-server"]
        .map(|path| fixture.path(format!("{START}/{path}")));
    let before = retained.each_ref().map(|path| fs::read(path).unwrap());
    for (fault, diagnostic) in [
        ("frame-short", Some("truncated staged release input")),
        ("frame-digest", Some("install manifest checksum mismatch")),
        ("candidate-digest", Some("install manifest checksum mismatch")),
        ("candidate-symlink", None),
        ("bundle-mode", None),
        ("manifest-digest", None),
    ] {
        fixture.write(fault, b"");
        let output = cli(&fixture, "update", &["--from-dir".as_ref(), release.as_os_str()]);
        let manifest_fault = fault == "manifest-digest";
        assert_eq!(
            assert_result(&output, 1)["error"],
            if manifest_fault {
                "a2_update_failed"
            } else {
                "a2_stage_failed"
            },
            "{fault}"
        );
        let received = fixture.path("receive-length").exists();
        assert_eq!(received, manifest_fault, "{fault}");
        if let Some(diagnostic) = diagnostic {
            let actual = fs::read_to_string(fixture.path("verification-error")).unwrap();
            assert_eq!(actual, format!("echo-bridge install: {diagnostic}\n"));
            fs::remove_file(fixture.path("verification-error")).unwrap();
        }
        if manifest_fault {
            assert_eq!(
                fs::read_to_string(fixture.path("transaction-error")).unwrap(),
                "install manifest checksum mismatch"
            );
        }
        assert_eq!(retained.each_ref().map(|path| fs::read(path).unwrap()), before);
        assert_eq!(fs::read(fixture.path("boot-count")).unwrap(), b"0");
        assert_clean(&fixture);
        fs::remove_file(fixture.path(fault)).unwrap();
        writeln!(
            std::io::stdout(),
            "Stage refusal {fault}: exit=1 receiver_ran={received} stages=0"
        )
        .unwrap();
    }
}

#[test]
#[ignore = "requires prebuilt native echo-setup and echo-setup-test-adb"]
fn t3_a2_windows_stage_forced_config_refuses_bytes_after_ctrl_z() {
    let (fixture, _service) = installed_fixture();
    fixture.write("windows-text-mode", b"");
    let retained =
        ["private/bridge.toml", "bin/.install/receipt.json"].map(|path| fixture.path(format!("{START}/{path}")));
    let before = retained.each_ref().map(|path| fs::read(path).unwrap());
    let config = fixture.path("supplied.toml");
    let invalid = [CONFIG.as_bytes(), b"\x1ainvalid suffix"].concat();
    fs::write(&config, &invalid).unwrap();
    let original = bundle(&fixture, "0.2.0");
    let output = cli(
        &fixture,
        "install",
        &[
            "--from-dir".as_ref(),
            original.as_os_str(),
            "--force".as_ref(),
            "--config".as_ref(),
            config.as_os_str(),
        ],
    );
    assert_eq!(assert_result(&output, 1)["error"], "setup_config_invalid");
    assert_eq!(fs::read(fixture.path("received-config")).unwrap(), invalid);
    assert_eq!(
        fs::read_to_string(fixture.path("transaction-error")).unwrap(),
        "invalid install configuration"
    );
    assert_eq!(retained.map(|path| fs::read(path).unwrap()), before);
    assert!(
        !fs::read_to_string(fixture.path("ledger"))
            .unwrap()
            .contains(&files::digest(File::open(config).unwrap()).unwrap())
    );
    assert_clean(&fixture);
}
