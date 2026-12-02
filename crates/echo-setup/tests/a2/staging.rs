//! T3: drive the native orchestration with a verified synthetic policy and
//! the same process/loopback boundaries as the native CLI fixture.
use super::*;

#[path = "recovery.rs"]
mod recovery;
#[path = "service.rs"]
mod service;

type Test<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const STEPS: [&str; 4] = [
    "1. Verify the release and select one rooted Echo.",
    "2. Stage and install A2, then wait for reboot.",
    "3. Complete ChatGPT sign-in, then Port OS linking when required.",
    "4. Say Computer. Confirm a fresh wake and run doctor.",
];

fn fixture(options: &[&str]) -> std::result::Result<(Scratch, Options), Box<dyn std::error::Error>> {
    let file = format!("echo-setup-test-adb{}", std::env::consts::EXE_SUFFIX);
    let test = std::env::current_exe()?;
    let executable = test
        .ancestors()
        .map(|parent| parent.join(&file))
        .find(|path| path.is_file())
        .ok_or("Cargo-built fake adb missing")?;
    let root = Scratch::create().map_err(|_| "fixture root")?;
    let adb = root.0.join(file);
    fs::copy(executable, &adb)?;
    let release = root.0.join("bundle");
    let mut sums = std::collections::BTreeMap::new();
    for name in integrity::REQUIRED {
        let member = release.join(name);
        fs::create_dir_all(member.parent().ok_or("bundle parent missing")?)?;
        fs::write(member, b"public fixture")?;
        sums.insert(name, integrity::digest(b"public fixture"));
    }
    fs::write(
        release.join("MANIFEST"),
        serde_json::to_vec(&serde_json::json!({"format":1,"version":"0.2.0","files":sums}))?,
    )?;
    fs::write(root.0.join("devices"), "SYNTHETIC-DEVICE\tdevice\n")?;
    let args = ["install", "--install-path", "a2", "--adb"]
        .into_iter()
        .map(std::ffi::OsString::from)
        .chain([adb.into_os_string(), "--from-dir".into(), release.into_os_string()])
        .chain(options.iter().map(std::ffi::OsString::from));
    let options = Options::parse(args).map_err(|_| "invalid fixture invocation")?;
    Ok((root, options))
}

fn ready(root: &Scratch) -> std::result::Result<service::Service, Box<dyn std::error::Error>> {
    let service = service::Service::new(&root.0)?;
    let config =
        include_str!("../../../../examples/bridge.echo.toml").replace("/data/local/echo-bridge/", "/data/local/echo/");
    fs::write(root.0.join("setup-config"), config)?;
    let clock = std::time::UNIX_EPOCH.elapsed()?.as_secs();
    fs::write(
        root.0.join("doctor"),
        format!("hassmic=ok\negress=ok\nclock={clock}\ndisk_free=262144\nprocess_user=nobody\n"),
    )?;
    fs::write(root.0.join("link-state"), "linked")?;
    Ok(service)
}

#[tokio::test]
async fn t3_a2_install_stages_bare_root_reboots_and_confirms_verified_version() -> Test {
    fresh_journey(false, None).await
}

#[tokio::test]
async fn t3_c1_install_stages_one_binary_then_reboots_and_guides_setup() -> Test {
    fresh_journey(true, None).await
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction() -> Test {
    let executable = std::env::var_os("ECHO_SETUP_TEST_C1_DRIVER").ok_or("missing prebuilt echo-bridge test")?;
    fresh_journey(true, Some(std::path::Path::new(&executable))).await
}

async fn fresh_journey(native: bool, driver: Option<&std::path::Path>) -> Test {
    let (root, mut options) = fixture(&["--timeout-seconds", "8"])?;
    if native {
        make_native(&root)?;
        options.install_path = None;
    }
    let _service = ready(&root)?;
    if let Some(driver) = driver {
        seed_device(&root, driver)?;
    }
    let server = serve_release(&mut options, bundle_archive(&root, None)?).await?;
    fs::write(root.0.join("no-hassmic"), "")?;
    fs::write(root.0.join("capture-a2"), "")?;
    let (prompts, accounts) = prompted_accounts(&root).await?;
    let messages = std::cell::RefCell::new(Vec::new());
    let actual = install_with_policy(
        &options,
        |prompt| {
            let event = serde_json::to_value(prompt).map_err(|_| Failure("output_failed"))?;
            let code = event["user_code"].as_str().ok_or(Failure("output_failed"))?;
            messages.borrow_mut().push(code.to_owned());
            prompts.send(()).map_err(|_| Failure("output_failed"))
        },
        || Err(Failure("legacy_wake")),
        |step| {
            messages.borrow_mut().push(step.to_owned());
            if step == STEPS[3] {
                let calls =
                    fs::read_to_string(root.0.join("ledger")).map_err(|_| Failure("test_confirmation_failed"))?;
                assert!(
                    calls.contains("--host confirm-cursor"),
                    "wake was requested before the baseline"
                );
                fs::write(
                    root.0.join("confirm-evidence"),
                    "wake=confirmed\nlink=connected\nrun=started\n",
                )
                .map_err(|_| Failure("test_confirmation_failed"))?;
            }
            Ok(())
        },
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    let terminal = crate::cli::output::terminal_event(
        "install",
        actual.map(|version| crate::cli::output::installed("install", &version)),
    );
    assert_eq!(
        terminal,
        serde_json::json!({"type":"result","command":"install","ok":true,"version":"0.2.0","setup":"complete"})
    );
    server.await??;
    accounts.await??;
    let mut expected = vec![STEPS[0], STEPS[1], STEPS[2], "TEST-CODE", "TEST-LINK", STEPS[3]];
    if native {
        expected.push("Doctor: 5/5 device checks passed.");
        assert_c1_dispatch(&root)?;
        if driver.is_some() {
            let remote = root.0.join("data/local/echo");
            assert_eq!(fs::read(root.0.join("selected-screen"))?, b"fixture-apk:native-c1");
            assert_eq!(
                fs::read(remote.join("bin/current"))?,
                fs::read(root.0.join("bundle/bin/echo-bridge"))?
            );
            assert!(!remote.join("bin/echo-screen.apk").exists());
            assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
        }
    } else {
        assert_eq!(fs::read(root.0.join("captured-core"))?, b"public fixture");
        assert_fresh_dispatch(&root)?;
    }
    assert_eq!(messages.into_inner(), expected);
    Ok(())
}

fn seed_device(root: &Scratch, driver: &std::path::Path) -> Test {
    let driver = driver.to_str().ok_or("driver path is not UTF-8")?;
    for (path, bytes) in [
        ("native-driver", driver.as_bytes()),
        ("boot-count", b"0"),
        ("vendor/etc/selinux/precompiled_sepolicy", b"original policy"),
        (
            "system/local/models/keyword/en-US/COMPUTER/pryon.manifest",
            b"stock model manifest",
        ),
    ] {
        let path = root.0.join(path);
        fs::create_dir_all(path.parent().ok_or("fixture path missing parent")?)?;
        fs::write(path, bytes)?;
    }
    fs::create_dir_all(root.0.join("system/etc/init"))?;
    fs::create_dir_all(root.0.join("data/local"))?;
    Ok(())
}

fn make_native(root: &Scratch) -> Test {
    let source = root.0.join("bundle");
    let path = source.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let members = manifest["files"].as_object_mut().ok_or("missing files")?;
    for name in integrity::LEGACY_MEMBERS {
        fs::remove_file(source.join(name))?;
        members.remove(*name);
    }
    use sha2::{Digest as _, Sha256};
    let apk = b"fixture-apk:native-c1";
    let tag = b"PORTOS_ECHO_APK_PAYLOAD_1!".map(|byte| byte ^ 0xa5);
    let bridge = [
        tag.as_slice(),
        Sha256::digest(apk).as_slice(),
        &(apk.len() as u32).to_le_bytes(),
        apk,
    ]
    .concat();
    fs::write(source.join("bin/echo-bridge"), &bridge)?;
    members.insert("bin/echo-bridge".to_owned(), integrity::digest(&bridge).into());
    manifest["format"] = 2.into();
    manifest["components"] = serde_json::json!({"echo_screen":{"sha256":integrity::digest(apk)}});
    fs::write(path, serde_json::to_vec(&manifest)?)?;
    fs::write(root.0.join("native-release"), "")?;
    Ok(())
}

fn assert_c1_dispatch(root: &Scratch) -> Test {
    let commands: Vec<Vec<String>> = fs::read_to_string(root.0.join("ledger"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(commands[0], ["devices"]);
    assert!(commands[1..].iter().all(|args| args[..2] == ["-s", "SYNTHETIC-DEVICE"]));
    let pushes: Vec<_> = commands
        .iter()
        .filter(|args| args.get(2).is_some_and(|arg| arg == "push"))
        .collect();
    assert_eq!(pushes.len(), 1);
    assert!(pushes[0][4].ends_with("/bundle/bin/echo-bridge"));
    let position = |fragment: &str| {
        commands
            .iter()
            .position(|command| command.last().is_some_and(|arg| arg.contains(fragment)))
            .ok_or("missing operation")
    };
    assert!(position("--receive-stage")? < position("install --magiskpolicy")?);
    let reboot = commands
        .iter()
        .position(|command| command.last().is_some_and(|arg| arg == "reboot"))
        .ok_or("missing reboot")?;
    assert!(position("install --magiskpolicy")? < reboot);
    assert!(position("getprop sys.boot_completed")? < position("--host prepare-screen")?);
    assert!(position("--host prepare-screen")? < position("--host ensure-signin")?);
    assert!(position("--host ensure-signin")? < position("--host link")?);
    assert!(position("--host confirm-check")? < position("--host doctor")?);
    assert_eq!(fs::read(root.0.join("forwards.json"))?, b"[]");
    Ok(())
}

fn assert_fresh_dispatch(root: &Scratch) -> Test {
    let commands: Vec<Vec<String>> = fs::read_to_string(root.0.join("ledger"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(commands[0], ["devices"]);
    assert!(commands[1..].iter().all(|args| args[..2] == ["-s", "SYNTHETIC-DEVICE"]));
    let calls: Vec<_> = commands.iter().filter_map(|args| args.last()).collect();
    assert!(
        !calls
            .iter()
            .any(|call| call.contains("prepare-archive") || call.contains("/runas"))
    );
    assert_fresh_order(&calls)?;
    assert_eq!(fs::read_to_string(root.0.join("forwards.json"))?, "[]");
    Ok(())
}

fn assert_fresh_order(calls: &[&String]) -> Test {
    let index = |expected: &str| {
        calls
            .iter()
            .position(|call| call.contains(expected))
            .ok_or("expected command missing")
    };
    assert!(index("id -ru && id -u")? < index("/magiskpolicy")?);
    assert!(index("--host-stage --no-reboot")? < index("rm -rf '/data/local/echo-setup-")?);
    let reboot = calls
        .iter()
        .position(|call| call.as_str() == "reboot")
        .ok_or("no reboot request")?;
    assert!(index("rm -rf '/data/local/echo-setup-")? < reboot);
    assert!(index("--host request-park")? < reboot);
    assert!(reboot < index("getprop sys.boot_completed")?);
    assert!(index("getprop sys.boot_completed")? < index("--host startup")?);
    assert!(index("--host startup")? < index("--host ensure-signin")?);
    let resume = calls
        .iter()
        .position(|call| call.ends_with("--host start"))
        .ok_or("missing supervisor resume")?;
    assert!(index("--host ensure-signin")? < resume);
    assert!(index("--host ensure-signin")? < index("--host status")?);
    assert!(index("--host status")? < index("--host confirm-cursor")?);
    assert!(index("--host confirm-check")? < index("--host doctor")?);
    Ok(())
}

async fn prompted_accounts(
    root: &Scratch,
) -> Test<(
    tokio::sync::mpsc::UnboundedSender<()>,
    tokio::task::JoinHandle<std::io::Result<()>>,
)> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    fs::write(
        root.0.join("account-barrier"),
        listener.local_addr()?.port().to_string(),
    )?;
    fs::write(root.0.join("prompt-accounts"), "")?;
    fs::write(root.0.join("needs-signin"), "")?;
    fs::write(root.0.join("health-starting"), "")?;
    fs::write(root.0.join("link-state"), "link_required")?;
    fs::write(
        root.0.join("confirm-evidence"),
        "wake=pending\nlink=pending\nrun=pending\n",
    )?;
    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let root = root.0.clone();
    let worker = tokio::spawn(async move {
        for last in [false, true] {
            let (mut socket, _) = listener.accept().await?;
            let mut ready = [0; 5];
            socket.read_exact(&mut ready).await?;
            assert_eq!(&ready, b"ready");
            received
                .recv()
                .await
                .ok_or_else(|| std::io::Error::other("missing prompt"))?;
            if last {
                fs::write(root.join("link-state"), "linked")?;
            } else {
                fs::remove_file(root.join("needs-signin"))?;
            }
            socket.write_all(&[1]).await?;
        }
        Ok(())
    });
    Ok((sent, worker))
}

#[tokio::test]
async fn t3_a2_install_rejects_both_policy_digests_before_any_adb_invocation() -> Test {
    for (archive, diagnostic) in [
        (false, "magiskpolicy_archive_checksum_mismatch"),
        (true, "magiskpolicy_checksum_mismatch"),
    ] {
        let (root, options) = fixture(&[])?;
        let result = install_with_policy(
            &options,
            |_| Ok(()),
            || Ok(()),
            |_| Ok(()),
            &crate::Cancellation::default(),
            async { policy::tests::fixture(archive, false) },
        )
        .await;
        assert_eq!(result, Err(Failure(diagnostic)));
        let event = crate::cli::output::terminal_event("install", result.map(serde_json::Value::String));
        assert_eq!(crate::cli::output::exit_code(&event), 1);
        assert_eq!(event["error"], diagnostic);
        if archive {
            let expected = "Expected SHA-256 e5fafc1fa9486950ce9ba476f5723754d260014515ced72b4560238e6c560f3a.";
            assert_eq!(event["fix"], expected);
            assert_eq!(
                crate::cli::output::error_line(diagnostic),
                format!("echo-setup: magiskpolicy_checksum_mismatch. {expected}")
            );
        }
        assert!(!root.0.join("ledger").exists());
    }
    Ok(())
}

fn bundle_archive(root: &Scratch, invalid: Option<&str>) -> Test<Vec<u8>> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gzip);
    let source = root.0.join("bundle");
    for name in integrity::REQUIRED.iter().copied().chain(["MANIFEST"]) {
        if !source.join(name).is_file() {
            continue;
        }
        let bytes = fs::read(source.join(name))?;
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        tar.append_data(&mut header, name, bytes.as_slice())?;
    }
    if let Some(invalid) = invalid {
        let (name, kind) = match invalid {
            "traversal" => ("licenses/../bin/echo-bridge", tar::EntryType::Regular),
            "duplicate" => ("bin/echo-bridge", tar::EntryType::Regular),
            "link" => ("licenses/linked", tar::EntryType::Symlink),
            _ => ("licenses/undeclared", tar::EntryType::Regular),
        };
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_size(0);
        header.set_cksum();
        tar.append(&header, std::io::empty())?;
    }
    Ok(tar.into_inner()?.finish()?)
}

async fn serve_release(options: &mut Options, bytes: Vec<u8>) -> Test<tokio::task::JoinHandle<std::io::Result<()>>> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    options.from_dir = None;
    options.requested_version = Some("0.2.0".to_owned());
    let mut base = reqwest::Url::parse("http://127.0.0.1")?;
    base.set_port(Some(listener.local_addr()?.port()))
        .map_err(|()| "invalid fixture mirror port")?;
    options.release_base = base.into();
    let sums = format!("{}  echo-0.2.0-armv7.tar.gz\n", integrity::digest(&bytes));
    Ok(tokio::spawn(async move {
        for (filename, body) in [("SHA256SUMS", sums.as_bytes()), ("echo-0.2.0-armv7.tar.gz", &bytes)] {
            let (mut socket, _) = listener.accept().await?;
            let mut lines = tokio::io::BufReader::new(&mut socket).lines();
            assert_eq!(
                lines.next_line().await?,
                Some(format!("GET /v0.2.0/{filename} HTTP/1.1"))
            );
            while let Some(line) = lines.next_line().await? {
                if line.is_empty() {
                    break;
                }
            }
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await?;
            socket.write_all(body).await?;
        }
        Ok(())
    }))
}

#[tokio::test]
async fn t3_a2_install_rejects_unsafe_authenticated_archives_before_staging() -> Test {
    for invalid in ["traversal", "duplicate", "link", "undeclared"] {
        let (root, mut options) = fixture(&[])?;
        let server = serve_release(&mut options, bundle_archive(&root, Some(invalid))?).await?;
        fs::write(root.0.join("a2-installed"), "0.1.0\n")?;
        let result = install_with_policy(
            &options,
            |_| Err(Failure("unexpected_prompt")),
            || Err(Failure("unexpected_wake")),
            |_| Err(Failure("unexpected_instruction")),
            &crate::Cancellation::default(),
            async { policy::tests::fixture(true, true) },
        )
        .await;
        server.await??;
        let diagnostic = if invalid == "undeclared" {
            "manifest_mismatch"
        } else {
            "unsafe_release_archive"
        };
        assert_eq!(result, Err(Failure(diagnostic)), "{invalid}");
        assert!(!root.0.join("ledger").exists(), "{invalid}");
        assert_eq!(fs::read_to_string(root.0.join("a2-installed"))?, "0.1.0\n");
    }
    Ok(())
}

#[tokio::test]
async fn t3_a2_install_failed_transaction_cleans_staging_without_reboot_or_account() -> Test {
    let (root, options) = fixture(&[])?;
    fs::write(root.0.join("a2-install-failed"), b"")?;
    let result = install_with_policy(
        &options,
        |_| Err(Failure("unexpected_prompt")),
        || Err(Failure("unexpected_wake")),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    assert_eq!(result, Err(Failure("a2_install_failed")));
    assert!(!root.0.join("a2-installed").exists());
    assert!(!root.0.join("rebooted").exists());
    let calls: Vec<Vec<String>> = fs::read_to_string(root.0.join("ledger"))?
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    let commands: Vec<_> = calls.iter().filter_map(|call| call.last()).collect();
    assert!(commands.iter().any(|cmd| cmd.contains("install --magiskpolicy")));
    assert!(
        !commands
            .iter()
            .any(|cmd| cmd.contains("mkdir") && cmd.contains("/data/local/echo/bin"))
    );
    assert!(
        commands
            .last()
            .is_some_and(|cmd| cmd.starts_with("rm -rf '/data/local/echo-setup-"))
    );
    assert!(!commands.iter().any(|cmd| cmd.contains("install --host ")));
    Ok(())
}
