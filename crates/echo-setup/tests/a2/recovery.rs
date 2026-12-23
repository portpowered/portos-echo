//! C1 failure and retry at the native setup boundaries.
use super::*;

#[tokio::test]
async fn t3_c1_install_resumes_after_the_screen_failed_without_pushing_or_rebooting_again() -> Test {
    let (root, mut options) = fixture(&[])?;
    make_native(&root)?;
    let _service = ready(&root)?;
    options.install_path = None;
    fs::write(root.0.join("screen-prepare-fails"), "")?;
    let cancellation = crate::Cancellation::default();
    let first = install_with_policy(
        &options,
        |_| Err(Failure("unexpected_prompt")),
        || Ok(()),
        |_| Ok(()),
        &cancellation,
        async { policy::tests::fixture(true, true) },
    )
    .await;
    assert_eq!(first, Err(Failure("screen_setup_failed")));
    let ledger = root.0.join("ledger");
    let first_calls = fs::read_to_string(&ledger)?;
    assert!(!first_calls.contains("--host ensure-signin"));
    assert!(first_calls.contains("rm -rf '/data/local/echo-setup-"));
    fs::remove_file(root.0.join("screen-prepare-fails"))?;
    fs::remove_file(&ledger)?;
    let doctor = fs::read_to_string(root.0.join("doctor"))?.replace("disk_free=262144", "disk_free=1");
    fs::write(root.0.join("doctor"), doctor)?;
    let messages = std::cell::RefCell::new(Vec::new());
    let second = install_with_policy(
        &options,
        |_| Err(Failure("unexpected_prompt")),
        || Ok(()),
        |step| {
            messages.borrow_mut().push(step.to_owned());
            Ok(())
        },
        &cancellation,
        async { Err(Failure("unexpected_policy_fetch")) },
    )
    .await;
    assert_eq!(second, Err(Failure("a2_doctor_failed")));
    assert_eq!(
        messages.into_inner().last().map(String::as_str),
        Some("Doctor: 4/5 device checks passed. Failed: disk_free.")
    );
    let later_calls = fs::read_to_string(&ledger)?;
    assert!(!later_calls.contains("\"push\"") && !later_calls.contains("\"reboot\""));
    assert!(later_calls.contains("--host prepare-screen") && later_calls.contains("--host confirm-check"));
    assert_eq!(fs::read(root.0.join("forwards.json"))?, b"[]");
    Ok(())
}

#[tokio::test]
async fn t3_c1_legacy_request_refuses_verified_format_two_before_adb() -> Test {
    let (root, mut options) = fixture(&[])?;
    make_native(&root)?;
    options.install_path = Some(InstallPath::Legacy);
    let result = install_with_policy(
        &options,
        |_| Ok(()),
        || Ok(()),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { Err(Failure("unexpected_policy_fetch")) },
    )
    .await;
    assert_eq!(result, Err(Failure("native_release_requires_a2")));
    assert!(!root.0.join("ledger").exists());
    Ok(())
}

#[tokio::test]
async fn t3_c1_update_requires_an_installed_native_owner_before_staging() -> Test {
    let (root, mut options) = fixture(&[])?;
    make_native(&root)?;
    options.install_path = None;
    options.command = "update".to_owned();
    let result = install_with_policy(
        &options,
        |_| Ok(()),
        || Ok(()),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { Err(Failure("unexpected_policy_fetch")) },
    )
    .await;
    assert_eq!(result, Err(Failure("native_update_requires_owner")));
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    let calls: Vec<Vec<String>> = ledger
        .lines()
        .map(serde_json::from_str)
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], ["devices"]);
    assert!(calls[1][3].starts_with("for p in /data/local/echo/bin/.install "));
    Ok(())
}

#[tokio::test]
async fn t3_a2_lifecycle_resumes_only_its_own_pending_retirement() -> Test {
    for (command, pending, rebooted, outcome) in [
        ("uninstall", "uninstall", false, Ok(1)),
        ("rollback", "rollback", true, Ok(0)),
        (
            "uninstall",
            "uninstall --purge",
            false,
            Err(Failure("a2_owner_unverified")),
        ),
        ("uninstall", "rollback", true, Err(Failure("a2_owner_unverified"))),
    ] {
        let parsed = Options::parse([command].map(std::ffi::OsString::from)).map_err(|_| "invalid invocation")?;
        let (root, options) = fixture_for(parsed)?;
        fs::write(root.0.join("a2-installed"), "0.2.0\n")?;
        fs::write(root.0.join("retirement-pending"), pending)?;
        if rebooted {
            fs::write(root.0.join("rebooted"), "")?;
        }
        let result = crate::lifecycle::execute(&options).await;
        let ledger = fs::read_to_string(root.0.join("ledger"))?;
        let reboots = ledger.lines().filter(|line| line.ends_with(r#""reboot"]"#)).count();
        match outcome {
            Ok(expected) => {
                assert_eq!(
                    result.map(|value| value["ok"] == true),
                    Ok(true),
                    "{command} after {pending}"
                );
                assert_eq!(reboots, expected);
                assert!(!root.0.join("a2-installed").exists());
            }
            Err(failure) => {
                assert_eq!(result, Err(failure));
                assert_eq!(reboots, 0);
                assert!(!ledger.contains("finish-retirement"));
                assert!(root.0.join("retirement-pending").exists());
            }
        }
    }
    Ok(())
}

/// The retained A2 release survives a wake window that expires on the paused clock.
#[tokio::test]
async fn t3_a2_install_incomplete_wake_exits_three_and_keeps_the_retained_install() -> Test {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let (root, mut options) = fixture(&["--timeout-seconds", "10"])?;
    let _service = ready(&root)?;
    options.install_path = None;
    fs::write(root.0.join("a2-installed"), "0.2.0\n")?;
    fs::write(root.0.join("process-user"), "nobody")?;
    let evidence = "wake=confirmed\nlink=connected\nrun=started\n";
    fs::write(root.0.join("confirm-evidence"), evidence)?;
    fs::write(root.0.join("trace-projection"), "wyoming.run_started\trun-1\t-\nend\n")?;
    let barrier = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    fs::write(root.0.join("trace-barrier"), barrier.local_addr()?.port().to_string())?;
    let cancellation = crate::Cancellation::default();
    let mut install = Box::pin(install_with_policy(
        &options,
        |_| Err(Failure("unexpected_prompt")),
        || Err(Failure("legacy_wake")),
        |_| Ok(()),
        &cancellation,
        async { Err(Failure("unexpected_policy_fetch")) },
    ));
    // Let the first projection report admission without playback, then hold
    // the next adb child while the absolute deadline passes.
    let pending = async {
        let mut ready = [0; 5];
        let (mut first, _) = barrier.accept().await?;
        first.read_exact(&mut ready).await?;
        assert_eq!(&ready, b"ready");
        first.write_all(&[1]).await?;
        let (mut second, _) = barrier.accept().await?;
        second.read_exact(&mut ready).await?;
        assert_eq!(&ready, b"ready");
        Ok::<_, std::io::Error>(second)
    };
    let check = tokio::select! {
        result = &mut install => return Err(format!("early result: {result:?}").into()),
        socket = pending => socket?,
    };
    tokio::time::pause();
    // The deadline has room for a loaded runner; the paused clock passes it.
    tokio::time::advance(std::time::Duration::from_secs(11)).await;
    tokio::time::resume();
    let result = install.await;
    drop(check);
    let terminal = crate::cli::output::terminal_event(
        "install",
        result.map(|version| crate::cli::output::installed("install", &version)),
    );
    assert_eq!(terminal["error"], "setup_timeout");
    assert_eq!(crate::cli::output::exit_code(&terminal), 3);
    assert_eq!(fs::read_to_string(root.0.join("a2-installed"))?, "0.2.0\n");
    assert_eq!(fs::read_to_string(root.0.join("forwards.json"))?, "[]");
    let calls = fs::read_to_string(root.0.join("ledger"))?;
    assert!(calls.contains("--host confirm-check"));
    // Only the egress check before account work; the final doctor never ran.
    assert_eq!(calls.matches("--host doctor").count(), 1);
    Ok(())
}

/// An installed A2 release, signed out, that resumes at step 3.
fn retained_a2(timeout: &str) -> Test<(Scratch, Options, service::Service)> {
    let (root, mut options) = fixture(&["--timeout-seconds", timeout])?;
    let service = ready(&root)?;
    options.install_path = None;
    fs::write(root.0.join("a2-installed"), "0.2.0\n")?;
    fs::write(root.0.join("process-user"), "nobody")?;
    fs::write(root.0.join("needs-signin"), "")?;
    Ok((root, options, service))
}

async fn resume_install(options: &Options, steps: &std::cell::RefCell<Vec<String>>) -> crate::Result<String> {
    install_with_policy(
        options,
        |_| Err(Failure("unexpected_prompt")),
        || Err(Failure("legacy_wake")),
        |step| {
            steps.borrow_mut().push(step.to_owned());
            Ok(())
        },
        &crate::Cancellation::default(),
        async { Err(Failure("unexpected_policy_fetch")) },
    )
    .await
}

fn host_operations(root: &Scratch) -> Test<Vec<String>> {
    Ok(fs::read_to_string(root.0.join("ledger"))?
        .lines()
        .map(serde_json::from_str::<Vec<String>>)
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(|argv| argv.last()?.split_once("--host ").map(|(_, op)| op.to_owned()))
        .collect())
}

/// An Echo that never joined Wi-Fi: no account work, the bridge is handed
/// back (the device role serves Wi-Fi), and setup asks for Wi-Fi. The 20 s
/// setup deadline leaves no room to pause for a second probe.
#[tokio::test]
async fn t3_a2_install_without_internet_hands_the_echo_back_and_asks_for_wifi() -> Test {
    let (root, options, _service) = retained_a2("20")?;
    let doctor = fs::read_to_string(root.0.join("doctor"))?.replace("egress=ok", "egress=failed");
    fs::write(root.0.join("doctor"), doctor)?;
    fs::write(
        root.0.join("wifi-output"),
        "{\"type\":\"wifi-result\",\"data\":{\"version\":1,\"op\":\"status\",\"ok\":true,\"ssid\":null,\"reachable\":false}}\n",
    )?;
    let steps = std::cell::RefCell::new(Vec::new());
    assert_eq!(
        resume_install(&options, &steps).await,
        Err(Failure("setup_wifi_required"))
    );
    assert_eq!(steps.into_inner(), &STEPS[..2]);
    let operations = host_operations(&root)?;
    let after = operations
        .iter()
        .position(|op| op == "startup")
        .ok_or("missing startup")?;
    assert_eq!(operations[after + 1..], ["doctor", "stop", "recarry", "start"]);
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    assert!(ledger.contains("wifi status"), "the Wi-Fi listener was not awaited");
    assert_eq!(fs::read(root.0.join("forwards.json"))?, b"[]");
    Ok(())
}

/// By default the Echo screen signs in: setup hands the bridge over, never
/// runs a host sign-in, and waits until health reports the account.
#[tokio::test]
async fn t3_a2_install_waits_for_signin_on_the_echo_screen() -> Test {
    let (root, options, _service) = retained_a2("20")?;
    fs::write(root.0.join("signin-after-health"), "1")?;
    let steps = std::cell::RefCell::new(Vec::new());
    assert_eq!(resume_install(&options, &steps).await, Ok("0.2.0".to_owned()));
    assert!(!root.0.join("needs-signin").exists());
    assert_eq!(
        steps.into_inner()[2],
        "3. Finish setup on the Echo screen: tap Sign in for ChatGPT and use its code, then link Port OS when asked."
    );
    let operations = host_operations(&root)?;
    let index = |name: &str| operations.iter().position(|op| op == name).ok_or("missing operation");
    assert!(index("doctor")? < index("stop")?);
    assert!(index("stop")? < index("recarry")?);
    assert!(index("recarry")? < index("start")?);
    assert!(index("start")? < index("confirm-cursor")?);
    assert!(!operations.iter().any(|op| op.contains("signin")));
    Ok(())
}

/// After the Echo screen signed in, a Port OS link that fails is settled by
/// stopping the bridge; setup then starts it again instead of leaving it down.
#[tokio::test]
async fn t3_a2_link_failure_after_screen_signin_leaves_the_bridge_running() -> Test {
    let (root, options, _service) = retained_a2("20")?;
    fs::write(root.0.join("signin-after-health"), "1")?;
    fs::write(root.0.join("link-state"), "link_required")?;
    fs::write(root.0.join("account-failed"), "")?;
    let steps = std::cell::RefCell::new(Vec::new());
    assert_eq!(
        resume_install(&options, &steps).await,
        Err(Failure("setup_account_failed"))
    );
    let operations = host_operations(&root)?;
    let link = operations.iter().position(|op| op == "link").ok_or("missing link")?;
    let after: Vec<_> = operations[link + 1..]
        .iter()
        .filter(|op| *op != "setup-pairing")
        .collect();
    assert_eq!(after, ["stop", "start"]);
    assert!(!operations.iter().any(|op| op.contains("signin")));
    Ok(())
}

/// `--host-signin` keeps the parked host sign-in; a failed one hands the
/// supervisor back instead of leaving the Echo parked.
#[tokio::test]
async fn t3_a2_host_signin_failure_hands_the_supervisor_back() -> Test {
    let (root, mut options, _service) = retained_a2("20")?;
    options.sign_in = crate::cli::SignIn::Host;
    fs::write(root.0.join("account-failed"), "")?;
    let steps = std::cell::RefCell::new(Vec::new());
    assert_eq!(
        resume_install(&options, &steps).await,
        Err(Failure("setup_account_failed"))
    );
    let operations = host_operations(&root)?;
    let signin = operations
        .iter()
        .position(|op| op == "ensure-signin")
        .ok_or("missing sign-in")?;
    // The sign-in's screen observation reads the pairing concurrently, so
    // only the supervisor operations have a fixed order.
    let after: Vec<_> = operations[signin + 1..]
        .iter()
        .filter(|op| *op != "setup-pairing")
        .collect();
    assert_eq!(after, ["stop", "start"]);
    Ok(())
}

/// Runs `options` until the fake adb reports `barrier`, then presses Ctrl+C
/// while that adb child is still held, as an operator would.
async fn cancel_at(root: &Scratch, options: &Options, barrier: &str) -> Test<crate::Result<String>> {
    use tokio::io::AsyncReadExt as _;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    fs::write(root.0.join(barrier), listener.local_addr()?.port().to_string())?;
    let cancellation = crate::Cancellation::default();
    let mut setup = Box::pin(install_with_policy(
        options,
        |_| Ok(()),
        || Ok(()),
        |_| Ok(()),
        &cancellation,
        async { Err(Failure("unexpected_policy_fetch")) },
    ));
    let held = async {
        let mut ready = [0; 5];
        let (mut held, _) = listener.accept().await?;
        held.read_exact(&mut ready).await?;
        Ok::<_, std::io::Error>(held)
    };
    let held = tokio::select! {
        result = &mut setup => return Err(format!("early result: {result:?}").into()),
        held = held => held?,
    };
    cancellation.cancel();
    let result = setup.await;
    drop(held);
    fs::remove_file(root.0.join(barrier))?;
    Ok(result)
}

/// Ctrl+C at the voice step leaves the bridge running, as a timeout does: a
/// committed update and a resumed install both end with `start`.
#[tokio::test]
async fn t3_a2_cancel_at_the_voice_step_leaves_the_bridge_running() -> Test {
    for command in ["update", "install"] {
        let (root, mut options, _service) = retained_a2("20")?;
        fs::remove_file(root.0.join("needs-signin"))?;
        fs::write(root.0.join("update-response"), "parked 0.2.0\n")?;
        options.command = command.to_owned();
        // The A2 fake reports each voice check, not the cursor read.
        let result = cancel_at(&root, &options, "wake-barrier").await?;
        assert_eq!(result, Err(Failure("setup_cancelled")), "{command}");
        let operations = host_operations(&root)?;
        let check = operations
            .iter()
            .rposition(|op| op.starts_with("confirm-check "))
            .ok_or("missing voice check")?;
        assert_eq!(operations[check + 1..], ["start"], "{command} {operations:?}");
    }
    Ok(())
}

/// Ctrl+C while a host sign-in runs on the Echo keeps the park that settles
/// it and says so; running install again signs in and starts the bridge.
#[tokio::test]
async fn t3_a2_cancel_during_host_signin_keeps_the_park_until_install_runs_again() -> Test {
    let (root, mut options, _service) = retained_a2("20")?;
    options.sign_in = crate::cli::SignIn::Host;
    let result = cancel_at(&root, &options, "account-barrier").await?;
    assert_eq!(result, Err(Failure("setup_account_cancelled")));
    let fix = crate::cli::output::error_line("setup_account_cancelled");
    assert!(fix.contains("stays stopped. Run install again"), "{fix}");
    let operations = host_operations(&root)?;
    let signin = operations
        .iter()
        .position(|op| op == "ensure-signin")
        .ok_or("missing sign-in")?;
    let after: Vec<_> = operations[signin + 1..]
        .iter()
        .filter(|op| *op != "setup-pairing")
        .collect();
    assert_eq!(after, ["stop"]);
    // The fake's host sign-in does not sign the core in; the retry finds it signed in.
    fs::remove_file(root.0.join("needs-signin"))?;
    fs::remove_file(root.0.join("ledger"))?;
    let steps = std::cell::RefCell::new(Vec::new());
    assert_eq!(resume_install(&options, &steps).await, Ok("0.2.0".to_owned()));
    let operations = host_operations(&root)?;
    let signin = operations
        .iter()
        .position(|op| op == "ensure-signin")
        .ok_or("missing second sign-in")?;
    assert!(operations[signin..].iter().any(|op| op == "start"));
    Ok(())
}
