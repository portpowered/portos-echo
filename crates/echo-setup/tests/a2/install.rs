use super::*;

const STEPS: [&str; 4] = [
    "1. Verify the release and select one rooted Echo.",
    "2. Stage and install A2, then wait for reboot.",
    "3. Finish setup on the Echo screen: tap Sign in for ChatGPT and use its code, then link Port OS when asked.",
    "4. Say Computer, pause, then ask a question. Wait for a played reply before doctor.",
];

fn retained() -> Result<Fixture> {
    let fixture = Fixture::new()?;
    fs::write(fixture.0.join("a2-installed"), "0.2.0\n")?;
    fs::write(fixture.0.join("process-user"), "nobody")?;
    fs::write(fixture.0.join("link-state"), "linked")?;
    let config =
        include_str!("../../../../examples/bridge.echo.toml").replace("/data/local/echo-bridge/", "/data/local/echo/");
    fs::write(fixture.0.join("setup-config"), config)?;
    let clock = std::time::UNIX_EPOCH.elapsed()?.as_secs();
    fs::write(
        fixture.0.join("doctor"),
        format!("hassmic=ok\negress=ok\nclock={clock}\ndisk_free=262144\nprocess_user=nobody\n"),
    )?;
    Ok(fixture)
}

#[cfg(target_os = "linux")]
#[path = "../confirmation/projection.rs"]
mod trace_projection;
#[path = "../confirmation/update.rs"]
mod update;

#[test]
fn t3_install_disk_preflight_resumes_the_retained_release_and_runs_the_four_steps() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("capacity-failed"), b"")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    let messages: Vec<_> = String::from_utf8(output.stdout)?
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    assert_eq!(messages.len(), 5);
    for (event, step) in messages.iter().zip(STEPS) {
        assert_eq!(*event, serde_json::json!({"type":"instruction","message":step}));
    }
    assert_eq!(result["version"], "0.2.0");
    assert_eq!(result["setup"], "complete");
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    let calls = fixture.ledger()?;
    assert!(calls[1..].iter().all(|argv| argv[..2] == ["-s", "SYNTHETIC-DEVICE"]));
    let operations: Vec<_> = calls.iter().filter_map(|argv| argv.last()).collect();
    for forbidden in [
        "/runas",
        "--magiskpolicy",
        "--host link",
        "--host signin",
        "--host ensure-signin",
        "install-capacity",
    ] {
        assert!(!operations.iter().any(|command| command.contains(forbidden)));
    }
    let index = |operation: &str| {
        operations
            .iter()
            .position(|command| command.contains(operation))
            .ok_or("missing setup operation")
    };
    // The egress check, then the hand-over to the Echo's own sign-in.
    let order = ["startup", "doctor", "recarry", "status", "confirm-cursor"];
    for pair in order.windows(2) {
        assert!(index(&format!("--host {}", pair[0]))? < index(&format!("--host {}", pair[1]))?);
    }
    let doctor = operations
        .iter()
        .rposition(|command| command.contains("--host doctor"))
        .ok_or("missing doctor")?;
    assert!(index("--host confirm-check")? < doctor);
    Ok(())
}

#[test]
fn t3_a2_install_rejects_unverified_owner_root_and_version_before_account_work() -> Result {
    for (file, value, expected) in [
        ("a2-installed", "bad version\n", "a2_owner_unverified"),
        ("not-root", "", "a2_root_required"),
        ("a2-installed", "0.1.0\n", "a2_version_mismatch"),
    ] {
        let fixture = retained()?;
        fs::write(fixture.0.join(file), value)?;
        let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(private_output(&output)?["error"], expected);
        assert!(!fixture.ledger()?.iter().filter_map(|argv| argv.last()).any(
            |command| command.contains("--host stop")
                || command.contains("--host ensure-signin")
                || command.contains("--host confirm-cursor")
                || command.contains("--magiskpolicy")
        ));
    }
    Ok(())
}

fn shell_commands(fixture: &Fixture) -> Result<Vec<String>> {
    Ok(fixture
        .ledger()?
        .into_iter()
        .filter_map(|mut argv| argv.pop())
        .collect())
}

#[test]
fn t3_a2_install_repairs_a_release_that_never_ran_with_the_staged_binary() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("a2-installed"), "0.1.0\n")?;
    fs::write(fixture.0.join("repairable"), b"")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    assert_eq!(result["version"], "0.2.0");
    assert_eq!(result["setup"], "complete");
    let commands = shell_commands(&fixture)?;
    let index = |operation: &str| {
        commands
            .iter()
            .position(|command| command.contains(operation))
            .ok_or("missing repair operation")
    };
    assert!(index("h=/system/etc/init/portos-echo.rc; ")? < index(" install --repair --stage ")?);
    assert!(index(" install --repair --stage ")? < index("--host request-park")?);
    let reboot = commands
        .iter()
        .position(|command| command == "reboot")
        .ok_or("missing reboot")?;
    assert!(index("--host request-park")? < reboot);
    assert!(reboot < index("--host startup")?);
    assert!(!commands.iter().any(|command| command.contains("--magiskpolicy")));
    assert!(fixture.0.join("rebooted").exists());
    Ok(())
}

#[test]
fn t3_a2_install_resumes_through_installed_boot_unless_repairable() -> Result {
    // A release that ran keeps the version guard.
    let fixture = retained()?;
    fs::write(fixture.0.join("a2-installed"), "0.1.0\n")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "a2_version_mismatch");
    let commands = shell_commands(&fixture)?;
    assert!(
        commands
            .iter()
            .any(|command| command.starts_with("h=/system/etc/init/portos-echo.rc; "))
    );
    assert!(
        !commands
            .iter()
            .any(|command| command.contains(" install --repair ") || command.contains("--magiskpolicy"))
    );
    assert!(!fixture.0.join("rebooted").exists());

    // The release already installed never repairs itself.
    let fixture = retained()?;
    fs::write(fixture.0.join("repairable"), b"")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    assert_eq!(output.status.code(), Some(0), "{}", private_output(&output)?);
    assert!(
        !shell_commands(&fixture)?
            .iter()
            .any(|command| command.contains(" install --repair ") || command.contains("--magiskpolicy"))
    );
    assert!(!fixture.0.join("rebooted").exists());
    Ok(())
}

#[test]
fn t3_a2_install_preserves_active_owner_and_drains_forwards_if_doctor_fails() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("doctor"), "hassmic=failed\n")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    assert_eq!(output.status.code(), Some(1));
    let result = private_output(&output)?;
    assert_eq!(result["error"], "a2_doctor_failed");
    assert!(result["setup"].is_null());
    assert_eq!(fs::read_to_string(fixture.0.join("a2-installed"))?, "0.2.0\n");
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    Ok(())
}

#[tokio::test]
async fn t3_a2_install_resumes_signin_and_link_with_authorized_prompts_in_order() -> Result {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio::task::LocalSet::new().run_until(prompted()),
    )
    .await?
}

async fn prompted() -> Result {
    use tokio::io::AsyncBufReadExt;
    let (fixture, wake) = wake_fixture().await?;
    let (mut child, screen, barrier) = install_setup::start_prompted(&fixture, true).await?;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().ok_or("missing stdout")?).lines();
    let host = "3. Complete ChatGPT sign-in, then Port OS linking when required.";
    for message in [STEPS[0], STEPS[1], host] {
        instruction(&mut lines, message).await?;
    }
    install_setup::both_prompts(&mut lines, &screen, &barrier, true).await?;
    confirm_prompted_wake(&mut lines, &fixture, &wake).await?;
    let line = lines.next_line().await?.ok_or("missing result")?;
    let result: serde_json::Value = serde_json::from_str(&line)?;
    assert_eq!(result["setup"], "complete", "terminal error: {}", result["error"]);
    assert_eq!(lines.next_line().await?, None);
    let output = child.wait_with_output().await?;
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(output.stderr, b"");
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    Ok(())
}

async fn wake_fixture() -> Result<(Fixture, tokio::net::TcpListener)> {
    let fixture = retained()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    fs::write(
        fixture.0.join("wake-barrier"),
        listener.local_addr()?.port().to_string(),
    )?;
    Ok((fixture, listener))
}

async fn confirm_prompted_wake(
    lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    fixture: &Fixture,
    wake: &tokio::net::TcpListener,
) -> Result {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    instruction(lines, STEPS[3]).await?;
    // Fake ADB waits for the acknowledgement before reading confirmation evidence.
    let (mut check, _) = wake.accept().await?;
    let mut ready = [0; 5];
    check.read_exact(&mut ready).await?;
    assert_eq!(&ready, b"ready");
    fs::write(
        fixture.0.join("confirm-evidence"),
        "wake=confirmed\nlink=connected\nrun=started\n",
    )?;
    check.write_all(&[1]).await?;
    Ok(())
}

async fn instruction(
    lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    message: &str,
) -> Result {
    let line = lines.next_line().await?.ok_or("missing instruction")?;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&line)?["message"], message);
    Ok(())
}

#[test]
fn t3_a2_install_keeps_the_api_key_private_and_skips_chatgpt_signin() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("windows-text-mode"), b"")?;
    let config = fixture.0.join("setup-config");
    let contents = fs::read_to_string(&config)?
        .replace("mode = \"chatgpt\"", "mode = \"api_key\"")
        .replace('\n', "\r\n");
    fs::write(&config, &contents)?;
    fs::write(
        fixture.0.join("api-key-status-reply"),
        "echo-install: api-key-status completed\n",
    )?;
    let key = fixture.0.join("local-key");
    fs::write(&key, "SYNTHETIC-PRIVATE-KEY\r\n")?;
    let output = fixture
        .install()
        .arg("--from-dir")
        .arg(fixture.bundle()?)
        .arg("--config")
        .arg(&config)
        .arg("--force")
        .arg("--openai-api-key-file")
        .arg(key)
        .output()?;
    assert_eq!(output.status.code(), Some(0), "{}", private_output(&output)?);
    let commands: Vec<_> = fixture
        .ledger()?
        .into_iter()
        .filter_map(|argv| argv.last().cloned())
        .collect();
    assert_eq!(fs::read(fixture.0.join("staged-config"))?, fs::read(&config)?);
    let config = commands.iter().position(|cmd| cmd.contains("--host config-write"));
    let key = commands
        .iter()
        .position(|cmd| cmd.ends_with("--host api-key-write 'live.json'"));
    assert!(config.ok_or("configuration was not written")? < key.ok_or("API key was not written")?);
    assert!(
        !commands
            .iter()
            .any(|cmd| cmd.contains("signin") || cmd.contains("SYNTHETIC-PRIVATE-KEY"))
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("last-private-input"))?,
        "SYNTHETIC-PRIVATE-KEY"
    );
    assert!(!String::from_utf8(output.stdout)?.contains("SYNTHETIC-PRIVATE-KEY"));
    fs::write(fixture.0.join("local-key"), b"invalid\x1akey")?;
    let before = fixture.ledger()?;
    let invalid = fixture
        .install()
        .arg("--openai-api-key-file")
        .arg(fixture.0.join("local-key"))
        .output()?;
    assert_eq!(invalid.status.code(), Some(1));
    assert_eq!(private_output(&invalid)?["error"], "api_key_file_invalid");
    assert_eq!(fixture.ledger()?, before);
    Ok(())
}

#[test]
fn t3_a2_install_explicit_legacy_keeps_the_existing_bundle_dispatch() -> Result {
    let fixture = Fixture::new()?;
    fs::write(fixture.0.join("windows-text-mode"), b"")?;
    fs::write(fixture.0.join("link-state"), "linked")?;
    let output = fixture
        .install()
        .args(["--install-path", "legacy", "--from-dir"])
        .arg(fixture.bundle()?)
        .output()?;
    assert_eq!(output.status.code(), Some(0), "{}", private_output(&output)?);
    let commands: Vec<_> = fixture
        .ledger()?
        .into_iter()
        .filter_map(|args| args.last().cloned())
        .collect();
    assert!(commands.iter().any(|cmd| cmd.contains("--device install --bundle")));
    assert!(commands.iter().any(|cmd| cmd.ends_with("--device start")));
    assert_eq!(
        fs::read(fixture.0.join("adapter-input"))?,
        echo_setup::DEVICE_SCRIPT.as_bytes()
    );
    assert!(commands.iter().any(|cmd| cmd.contains("--device confirm-check")));
    assert!(
        !commands
            .iter()
            .any(|cmd| cmd.contains("--host") || cmd.contains("--magiskpolicy"))
    );
    Ok(())
}

#[test]
fn t3_a2_install_refuses_wrong_running_identity_or_release_before_signin() -> Result {
    for (user, version, error) in [
        ("root", "0.2.0", "unsafe_process_user"),
        ("nobody", "0.1.0", "a2_version_mismatch"),
    ] {
        let fixture = retained()?;
        fs::write(
            fixture.0.join("status"),
            format!(
                "process=running\nprocess_user={user}\nuptime_seconds=0\nhassmic_link=unavailable\nversion_current={version}\nversion_previous=null\n"
            ),
        )?;
        let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(private_output(&output)?["error"], error);
        assert!(!fs::read_to_string(fixture.0.join("ledger"))?.contains("--host ensure-signin"));
    }
    Ok(())
}

#[test]
fn t3_a2_install_missing_cursor_does_not_request_a_wake() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("confirm-cursor"), "")?;
    let output = fixture.install().arg("--from-dir").arg(fixture.bundle()?).output()?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], "setup_wake_unavailable");
    assert!(!String::from_utf8(output.stdout)?.contains("Say Computer"));
    let calls = fs::read_to_string(fixture.0.join("ledger"))?;
    assert!(calls.contains("--host confirm-cursor"));
    assert!(!calls.contains("--host confirm-check"));
    assert_eq!(calls.matches("--host doctor").count(), 1, "only the egress check ran");
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    Ok(())
}

#[test]
fn t3_a2_install_doctor_uses_a2_satellite_fix_with_the_existing_check_label() -> Result {
    let fixture = retained()?;
    let checks = fs::read_to_string(fixture.0.join("doctor"))?.replace("hassmic=ok", "hassmic=failed");
    fs::write(fixture.0.join("doctor"), checks)?;
    let output = fixture
        .command()
        .args(["doctor", "--json", "--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
        .output()?;
    assert_eq!(output.status.code(), Some(1));
    let result = private_output(&output)?;
    assert_eq!(result["auth_mode"], "chatgpt");
    assert_eq!(
        result["checks"][2],
        serde_json::json!({"name":"hassmic","ok":false,"fix":"Check the A2 device role and its local Wyoming socket."}),
    );
    assert!(!fs::read_to_string(fixture.0.join("ledger"))?.contains("/runas"));
    Ok(())
}

#[test]
fn t3_a2_doctor_passes_on_a_healthy_cronos_toybox_echo_and_still_reports_failures() -> Result {
    let fixture = retained()?;
    fs::write(fixture.0.join("cronos-toybox"), b"")?;
    let screen = camera_screen(&fixture, 2)?;
    let doctor = || {
        fixture
            .command()
            .args(["doctor", "--json", "--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
            .output()
    };
    let output = doctor()?;
    assert_eq!(output.status.code(), Some(0));
    let result = private_output(&output)?;
    let checks = result["checks"].as_array().ok_or("missing checks")?;
    assert_eq!(checks.iter().filter(|check| check["ok"] == true).count(), 8);
    assert_eq!(result["checks"][7]["report"]["still"]["width"], 1440);
    assert_eq!(result["auth_mode"], "chatgpt");

    let raw = fs::read_to_string(fixture.0.join("doctor"))?;
    let raw = raw
        .replace("disk_free=262144", "disk_free=1")
        .replace("egress=ok", "egress=timeout");
    fs::write(fixture.0.join("doctor"), raw)?;
    let output = doctor()?;
    assert_eq!(output.status.code(), Some(1));
    let result = private_output(&output)?;
    assert_eq!(
        result["checks"][3],
        serde_json::json!({"name":"egress","ok":false,"timed_out":true,
            "fix":"Timed out waiting for the device, so this check has no result. Run doctor again or pass a larger --timeout-seconds."}),
    );
    assert_eq!(
        result["checks"][5],
        serde_json::json!({"name":"disk_free","ok":false,"fix":"Free at least 256 MiB on the device data partition."}),
    );
    assert_eq!(result["checks"][4]["ok"], true);
    screen.join().map_err(|_| "camera screen panicked")??;
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    Ok(())
}

/// A paired screen answering each doctor camera check with a working camera's report.
fn camera_screen(fixture: &Fixture, checks: usize) -> Result<std::thread::JoinHandle<std::io::Result<()>>> {
    use std::io::{Read, Write};
    let screen = std::net::TcpListener::bind("127.0.0.1:0")?;
    let health = std::net::TcpListener::bind("127.0.0.1:0")?;
    let ports = [screen.local_addr()?.port(), health.local_addr()?.port()];
    let replies: Vec<_> = (0..checks).flat_map(|_| ports.map(|port| port.to_string())).collect();
    fs::write(fixture.0.join("forward-replies.json"), serde_json::to_vec(&replies)?)?;
    fs::write(fixture.0.join("setup-pairing"), "SYNTHETIC-PAIR\n")?;
    let body = r#"{"version":1,"verdict":"ok","reason":null,"shutter":"open","camera":null,"still":{"code":"OK","width":1440,"height":1080,"jpeg_bytes":120000,"ms":2200},"stream":{"code":"OK","frames":2,"width":640,"height":480,"first_frame_ms":900}}"#;
    Ok(std::thread::spawn(move || {
        let _health = health;
        for _ in 0..checks {
            let (mut stream, _) = screen.accept()?;
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte)?;
                request.push(byte[0]);
            }
            if !request.starts_with(b"POST /_screen/camera-check/v1?token=SYNTHETIC-PAIR ") {
                return Err(std::io::Error::other("unexpected camera check request"));
            }
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close";
            write!(stream, "{head}\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
        }
        Ok(())
    }))
}
