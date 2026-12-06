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
    let doctor = fs::read_to_string(root.0.join("doctor"))?.replace("egress=ok", "egress=failed");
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
        Some("Doctor: 4/5 device checks passed. Failed: egress.")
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
