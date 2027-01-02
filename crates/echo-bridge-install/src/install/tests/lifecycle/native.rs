use std::{
    io::Write as _,
    process::{Command, Output, Stdio},
    time::Duration,
};

use super::*;
use tokio::io::AsyncReadExt;

mod ota;

pub(super) fn apk_signer_fixture(certificate_id: u8, content: &[u8]) -> Vec<u8> {
    fn prefix(bytes: &[u8]) -> Vec<u8> {
        [u32::try_from(bytes.len()).unwrap().to_le_bytes().as_slice(), bytes].concat()
    }
    let certificate = prefix(&prefix(&[0x30, 0x01, certificate_id]));
    let payload = prefix(&[prefix(&[]), certificate, prefix(&[])].concat());
    let value = prefix(&prefix(&payload));
    let size = u64::try_from(value.len() + 4).unwrap();
    let block_len = (size + 8 + 24).to_le_bytes();
    let mut apk = content.to_vec();
    apk.extend(block_len);
    apk.extend(size.to_le_bytes());
    apk.extend(0x7109_871a_u32.to_le_bytes());
    apk.extend(value);
    apk.extend(block_len);
    apk.extend(b"APK Sig Block 42");
    let directory = u32::try_from(apk.len()).unwrap();
    apk.extend(b"PK\x05\x06");
    apk.extend([0; 12]);
    apk.extend(directory.to_le_bytes());
    apk.extend([0; 2]);
    apk
}

#[test]
#[ignore = "requires three signed APK fixtures built by the hosted release witness"]
fn t3_c1_lifecycle_checks_real_apk_signers_before_rotation() {
    let fixtures = PathBuf::from(std::env::var_os("ECHO_C1_SIGNER_FIXTURES").unwrap());
    let [first, second, foreign] =
        ["first.apk", "second.apk", "foreign.apk"].map(|name| fs::read(fixtures.join(name)).unwrap());
    assert_ne!(first, second);
    assert_screen_rotation(&first, &second, &foreign);
    writeln!(
        std::io::stdout(),
        "C1 signer witness: same-signer update and rollback promoted; foreign signer rejected before park, slots and receipt preserved"
    )
    .unwrap();
}

/// B6: an update copies `home/notes` into the exec workspace itself, since the
/// supervisor still runs the previous release. `home/notes` stays in place.
#[test]
fn t3_b6_lifecycle_update_copies_home_notes_into_the_workspace() {
    let first = apk_signer_fixture(1, b"first screen");
    let mut fixture = Fixture::new(false);
    fs::remove_file(fixture.path(format!("{START}/bin/next"))).unwrap();
    stage_c1(&fixture, "0.2.0", &first);
    assert_eq!(fixture.call_staged(false, true), Ok("installed"));
    seed_selection(fixture.root.path(), "current", false, 0);
    fixture.write("installed-screen.apk", &first);
    let home = fixture.path(format!("{START}/home"));
    fixture.write(&format!("{START}/home/notes/house/preferences.md"), b"synthetic note");
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    stage_c1(&fixture, "0.2.1", &apk_signer_fixture(1, b"second screen"));
    let update = Action::Update("/data/local/stage");
    assert_eq!(public_action(&mut fixture, update, false), Ok("promoted 0.2.1".into()));
    for path in ["workspace/notes/house/preferences.md", "notes/house/preferences.md"] {
        assert_eq!(fs::read(home.join(path)).unwrap(), b"synthetic note");
    }
    let mode = |path: &str| fs::metadata(home.join(path)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(
        [
            "",
            "workspace",
            "workspace/notes",
            "workspace/notes/house/preferences.md"
        ]
        .map(mode),
        [0o710, 0o700, 0o700, 0o600]
    );
}

#[path = "../../../../../echo-setup/tests/a2/service.rs"]
mod service;

#[test]
fn transaction_child() {
    let Ok(operation) = std::env::var("ECHO_SETUP_TEST_A2_OP") else {
        return;
    };
    let root = PathBuf::from(std::env::var_os("ECHO_SETUP_TEST_ROOT").unwrap());
    let response = response(&root, &operation);
    writeln!(
        std::io::stdout(),
        "\nTRANSACTION={}",
        serde_json::to_string(&response).unwrap()
    )
    .unwrap();
}

fn response(root: &Path, operation: &str) -> Result<String> {
    let files = files(root);
    let mut host = Fake::new(root.join("fork-fixture").exists());
    if operation == "reclaim-caches" {
        return reclaim_fixture(&files, &mut host);
    }
    if let Some(stage) = operation.strip_prefix("receive ") {
        super::super::super::host::stage::receive(&files, stage, std::io::stdin().lock())?;
        return Ok("release staged".into());
    }
    if let Some(stage) = operation.strip_prefix("activate ") {
        let parent = Path::new(stage).parent().ok_or("missing fixture stage")?;
        let input = Install {
            magiskpolicy: parent.join("magiskpolicy"),
            stage: Some(stage.into()),
            reboot: false,
            host_stage: true,
            untested_board: false,
        };
        host.policy_bytes = "controlled ARM32 policy asset";
        let receipt = transaction::run(&files, &mut host, input)?;
        return Ok(format!("echo-bridge install: {receipt}"));
    }
    if operation == "request-park" {
        Lifecycle::park(&mut host, &files)?;
        return Ok(String::new());
    }
    if operation == "config-write" {
        let receipt = transaction::active_receipt(&files)?;
        super::super::super::host::run(&files, &receipt, &[operation])?;
        return Ok(String::new());
    }
    let mut transaction = |action| transaction::lifecycle::run(&files, &mut host, action);
    match operation {
        "owner" => transaction::active_receipt(&files)?
            .current_release
            .ok_or("missing active release"),
        "startup" | "status" => status(root, &files, operation == "status"),
        "prepare-screen" => simulated_screen(&files),
        "start" => {
            let stop = root.join(START).join("private/run/stop");
            if stop.exists() {
                let fallback = root.join("reject-candidate").exists();
                Lifecycle::resume(&mut host, &files)?;
                seed_selection(root, if fallback { "previous" } else { "current" }, false, 0);
            }
            Ok(String::new())
        }
        "rollback" => transaction(Action::Rollback),
        "uninstall" => transaction(Action::Uninstall { purge: false }),
        "uninstall --purge" => transaction(Action::Uninstall { purge: true }),
        "finish-retirement" => transaction(Action::FinishRetirement),
        update => transaction(Action::Update(
            update.strip_prefix("update ").ok_or("unknown test operation")?,
        )),
    }
}

fn reclaim_fixture(files: &Files<'_>, host: &mut Fake) -> Result<String> {
    let mut frame = String::new();
    super::super::super::host::reclaim_active(
        files,
        |files| Lifecycle::park(host, files),
        |files| super::super::super::files::open_dir(&files.path("/data/local/echo/private")),
        |output| {
            frame.push_str(output);
            Ok(())
        },
    )?;
    Ok(frame)
}

fn simulated_screen(files: &Files<'_>) -> Result<String> {
    transaction::active_receipt(files)?;
    let slot = transaction::selected_slot(files)?;
    let image = files.trusted_file(&files.path(&format!("/data/local/echo/bin/{}", slot.name())))?;
    let screen = crate::screen_apk::selected(image)?.ok_or("missing embedded screen")?;
    let private = &files.path("/data/local/echo/private");
    let pairing = files::read_at(&files::open_dir(private)?, Path::new("screen-pairing.txt"))?;
    if files::read_text(pairing, 64)?.len() != 64 || !private.join("run/finished").is_file() {
        return Err("missing screen setup prerequisites");
    }
    fs::write(files.root.join("selected-screen"), screen).map_err(|_| "write screen fixture")?;
    Ok("screen ready".to_owned())
}

fn status(root: &Path, files: &Files<'_>, require_stable: bool) -> Result<String> {
    let receipt = transaction::active_receipt(files)?;
    let current = root.join(START).join("bin/current");
    let digest = files::digest(File::open(current).unwrap())?;
    let selected = transaction::lifecycle::selection(files, &digest)?;
    let parked = root.join(START).join("private/run/stop").exists();
    let ready = selected.and_then(|(slot, stable)| ((!require_stable || stable) && !parked).then_some(slot));
    let (current, previous) = receipt.versions(ready.unwrap_or(echo_boot::Slot::Current));
    let (process, user) = if ready.is_some() {
        ("running", "nobody")
    } else {
        ("stopped", "unavailable")
    };
    Ok(format!(
        "process={process}\nprocess_user={user}\nuptime_seconds=1\nhassmic_link=client connected\nversion_current={}\nversion_previous={}",
        current.unwrap_or("null"),
        previous.unwrap_or("null"),
    ))
}

fn artifact(name: &str) -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .ancestors()
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap()
}

fn setup_cli(fixture: &Fixture, verb: &str) -> Command {
    let mut command = Command::new(artifact("echo-setup"));
    command
        .env("ECHO_SETUP_TEST_ROOT", fixture.root.path())
        .env("ECHO_SETUP_TEST_A2_DRIVER", std::env::current_exe().unwrap())
        .args([verb, "--json", "--timeout-seconds", "5", "--adb"])
        .arg(artifact("echo-setup-test-adb"));
    command
}

fn cli(fixture: &Fixture, verb: &str, extra: &[&std::ffi::OsStr]) -> Output {
    setup_cli(fixture, verb).args(extra).output().unwrap()
}

#[test]
#[ignore = "requires prebuilt echo-bridge"]
fn t3_a2_device_lifecycle_public_cli_dispatches_to_the_android_root_guard() {
    let run = |args: &[&str]| {
        Command::new(artifact("echo-bridge"))
            .arg("install")
            .args(args)
            .output()
            .unwrap()
    };
    let help = run(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(help.stderr, b"");
    let help = String::from_utf8(help.stdout).unwrap();
    for form in [
        "echo-bridge install --update --stage ABSOLUTE_PATH [--no-reboot]",
        "echo-bridge install --repair --stage ABSOLUTE_PATH --host-stage --no-reboot",
        "echo-bridge install --rollback [--no-reboot]",
        "echo-bridge install --uninstall [--purge] [--no-reboot]",
    ] {
        assert!(help.lines().any(|line| line.trim_start() == form), "{form}");
    }
    for args in [
        &["--update", "--stage", "/public-fixture", "--no-reboot"][..],
        &["--repair", "--stage", "/public-fixture", "--host-stage", "--no-reboot"][..],
        &["--rollback"][..],
        &["--uninstall", "--purge", "--no-reboot"][..],
    ] {
        let guarded = run(args);
        assert_eq!(guarded.status.code(), Some(1), "{args:?}");
        assert_eq!(guarded.stdout, b"");
        assert_eq!(guarded.stderr, b"echo-bridge install: requires Android root\n");
    }
    for args in [
        &["--update"][..],
        &["--update", "--stage", "relative"][..],
        &["--rollback", "--purge"][..],
        &["--uninstall", "--update"][..],
        &["--repair", "--stage", "/public-fixture", "--no-reboot"][..],
        &["--repair", "--stage", "/public-fixture", "--host-stage"][..],
    ] {
        let invalid = run(args);
        assert_eq!(invalid.status.code(), Some(2), "{args:?}");
        assert_eq!(invalid.stdout, b"");
        assert_eq!(invalid.stderr, help.as_bytes());
    }
}

fn assert_result(output: &Output, code: i32) -> serde_json::Value {
    let body = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(code), "{body}");
    serde_json::from_str(body.lines().last().unwrap()).unwrap()
}

fn bundle(fixture: &Fixture, version: &str) -> PathBuf {
    stage_upgrade(fixture, version);
    let root = fixture.path("data/local/stage");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(root.join("MANIFEST")).unwrap()).unwrap();
    fs::remove_file(root.join("magiskpolicy")).ok();
    for name in [
        "scripts/echo-install.sh",
        "scripts/echo-install-release.sh",
        "scripts/echo-install-setup.sh",
        "examples/prompts/voice.md",
        "examples/prompts/runner.md",
        "LICENSE",
        "NOTICE",
        "licenses/codex/LICENSE",
        "licenses/codex/NOTICE",
        "licenses/ca/MPL-2.0.txt",
        "licenses/ca/NOTICE",
    ] {
        fixture.write(&format!("data/local/stage/{name}"), b"synthetic release member");
        manifest["files"][name] = files::digest(File::open(root.join(name)).unwrap()).unwrap().into();
    }
    fs::write(root.join("MANIFEST"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    root
}

fn installed_fixture() -> (Fixture, service::Service) {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    let service = setup_service(&fixture);
    (fixture, service)
}

fn setup_service(fixture: &Fixture) -> service::Service {
    let service = service::Service::new(fixture.root.path()).unwrap();
    fixture.write("fork-fixture", b"");
    fixture.write("devices", b"SYNTHETIC-DEVICE\tdevice\n");
    fixture.write("boot-count", b"0");
    fixture.write("link-state", b"linked");
    fixture.write(
        "setup-config",
        CONFIG
            .replace("/data/local/echo-bridge/", "/data/local/echo/")
            .as_bytes(),
    );
    let epoch = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    fixture.write(
        "doctor",
        format!("hassmic=ok\negress=ok\nclock={epoch}\ndisk_free=262144\nprocess_user=nobody\n").as_bytes(),
    );
    service
}

mod windows_stage;

#[test]
#[ignore = "requires prebuilt native echo-setup and echo-setup-test-adb"]
fn t3_a2_lifecycle_native_cli_runs_the_device_transaction() {
    let (fixture, service) = installed_fixture();
    seed_selection(fixture.root.path(), "current", false, 0);
    let original = bundle(&fixture, "0.2.0");
    let install = cli(&fixture, "install", &["--from-dir".as_ref(), original.as_os_str()]);
    assert_eq!(assert_result(&install, 0)["version"], "0.2.0");
    let release = bundle(&fixture, "0.2.1");
    let extra = ["--from-dir".as_ref(), release.as_os_str()];
    for _ in 0..2 {
        service::forward_replies(fixture.root.path(), service.screen_address, service.address).unwrap();
        let update = cli(&fixture, "update", &extra);
        assert_eq!(assert_result(&update, 0)["version"], "0.2.1");
        let signin = serde_json::json!({"type":"instruction",
            "message":"Complete ChatGPT sign-in when the Echo shows it, then Port OS linking when required."});
        let printed = String::from_utf8_lossy(&update.stdout);
        let events = printed
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok());
        assert_eq!(events.filter(|event| *event == signin).count(), 1);
    }
    check_failed_candidate_and_rollback(&fixture);
    assert_eq!(
        assert_result(&cli(&fixture, "uninstall", &["--purge".as_ref()]), 0)["purged"],
        true
    );
    assert_eq!(fs::read(fixture.path("boot-count")).unwrap(), b"1");
    assert!(!fixture.path(format!("{START}/private")).exists());
    assert_eq!(
        fs::read(fixture.path("system/etc/init/hassmic.rc")).unwrap(),
        LEGACY_HOOK.as_bytes()
    );
    assert_eq!(fs::read(fixture.path("forwards.json")).unwrap(), b"[]");
    let local = fs::read_dir(fixture.path("data/local")).unwrap();
    assert!(
        !local
            .map(|entry| entry.unwrap().file_name())
            .any(|name| name.to_string_lossy().starts_with("echo-setup-"))
    );
    writeln!(
        std::io::stdout(),
        "A2 native witness: install=0.2.0 update=0.2.1 fallback=0.2.1 failed_update=1 rollback=0.2.1 purged=true reboot=1 forwards=0 stages=0"
    ).unwrap();
}

#[tokio::test]
#[ignore = "requires prebuilt native echo-setup and echo-setup-test-adb"]
async fn t3_a2_lifecycle_native_cli_retires_after_cancelled_first_signin() {
    for verb in ["uninstall", "rollback"] {
        let (mut fixture, _service) = installed_fixture();
        Lifecycle::park(&mut fixture.host, &files(fixture.root.path())).unwrap();
        fixture.write("needs-signin", b"");
        fixture.write(&format!("{START}/private/preferences"), b"retained private data");
        fixture.write(&format!("{START}/home/prompts/voice.md"), b"retained home data");

        let result = tokio::time::timeout(Duration::from_secs(10), cancel_first_signin(&fixture))
            .await
            .unwrap();
        assert_eq!(assert_result(&result, 1)["error"], "setup_cancelled");
        assert!(fixture.path(format!("{START}/private/run/stop")).is_file());
        assert!(fixture.path(format!("{START}/private/run/finished")).is_file());
        assert_eq!(fs::read(fixture.path("forwards.json")).unwrap(), b"[]");
        assert_eq!(fs::read(fixture.path("boot-count")).unwrap(), b"0");

        let retired = assert_result(&cli(&fixture, verb, &[]), 0);
        assert_eq!(retired["ok"], true);
        assert_eq!(fs::read(fixture.path("boot-count")).unwrap(), b"1");
        assert!(!fixture.path("system/etc/init/portos-echo.rc").exists());
        assert!(!fixture.path(format!("{START}/bin/.install")).exists());
        assert!(!fixture.path(format!("{START}/private/run/stop")).exists());
        assert_eq!(
            fs::read(fixture.path("system/etc/init/hassmic.rc")).unwrap(),
            LEGACY_HOOK.as_bytes()
        );
        assert_eq!(
            fs::read(fixture.path(format!("{START}/private/preferences"))).unwrap(),
            b"retained private data"
        );
        assert_eq!(
            fs::read(fixture.path(format!("{START}/home/prompts/voice.md"))).unwrap(),
            b"retained home data"
        );
        let fork_data = if verb == "rollback" {
            b"retained private data".as_slice()
        } else {
            b"legacy bytes"
        };
        assert_eq!(
            fs::read(fixture.path("data/local/echo-bridge/private/preferences")).unwrap(),
            fork_data
        );
    }
}

async fn cancel_first_signin(fixture: &Fixture) -> Output {
    let barrier = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    fixture.write(
        "account-barrier",
        barrier.local_addr().unwrap().port().to_string().as_bytes(),
    );
    let mut command = tokio::process::Command::from(setup_cli(fixture, "install"));
    let child = command
        .arg("--from-dir")
        .arg(bundle(fixture, "0.2.0"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let (mut account, _) = barrier.accept().await.unwrap();
    let mut ready = [0; 5];
    account.read_exact(&mut ready).await.unwrap();
    assert_eq!(&ready, b"ready");
    let pid = rustix::process::Pid::from_raw(i32::try_from(child.id().unwrap()).unwrap()).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::INT).unwrap();
    child.wait_with_output().await.unwrap()
}

fn check_failed_candidate_and_rollback(fixture: &Fixture) {
    fixture.write("reject-candidate", b"");
    let release = bundle(fixture, "0.2.2");
    let extra = ["--from-dir".as_ref(), release.as_os_str()];
    assert_eq!(
        assert_result(&cli(fixture, "update", &extra), 1)["error"],
        "a2_version_mismatch"
    );
    let status = assert_result(&cli(fixture, "status", &[]), 0);
    assert_eq!(status["versions"]["current"], "0.2.1");
    assert_eq!(status["process_user"], "nobody");
    fs::remove_file(fixture.path("reject-candidate")).unwrap();
    assert_eq!(assert_result(&cli(fixture, "rollback", &[]), 0)["ok"], true);
    let status = assert_result(&cli(fixture, "status", &[]), 0);
    assert_eq!(status["versions"]["current"], "0.2.1");
    assert!(status["versions"]["previous"].is_null());
}
