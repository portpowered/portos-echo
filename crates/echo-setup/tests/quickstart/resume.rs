//! Resuming the quickstart: after `setup_wifi_required`, and on an Echo that already has a release installed.
use super::*;

const MISMATCH: &str =
    "echo-setup: a2_version_mismatch. The running or installed A2 release differs from the requested version.";

/// An Echo never on Wi-Fi: install stops with `setup_wifi_required`, Wi-Fi status is retried (counted sleeps)
/// while the Echo's listener starts, the operator joins here or on the Echo screen, and the install resumes.
#[test]
fn t3_quickstart_retries_wifi_status_and_resumes_after_setup_wifi_required() -> Result {
    let wifi_required = "echo-setup: setup_wifi_required. The Echo cannot reach the internet.";
    let error = |code: &str| wifi(&json!({"ok":false, "error":code}));
    for shell in SHELLS {
        for on_screen in [false, true] {
            let fixture = Fixture::new()?;
            let settled = if on_screen {
                wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))
            } else {
                wifi(&json!({"ok":true, "ssid":null, "reachable":false}))
            };
            fixture.replies(&json!({
                "devices": [devices(DEVICE)],
                "wifi-status": [error("wifi-unsupported"), error("wifi-unavailable"), {"code": 1},
                                error("wifi-busy"), settled],
                "wifi-join": [{"out": "Wi-Fi: Home (reachable)"}],
                "install": [{"err": wifi_required, "code": 1}, {"out": "Echo 0.2.0 installed."}],
                "status": [{"out": "not json"}],
            }))?;
            let answers: &[&str] = if on_screen { &[""] } else { &[SSID, PASSWORD, ""] };
            let output = fixture.run(shell, false, true, &["-ReleaseDir", &fixture.path("release")], answers)?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(
                code(&output),
                Some(0),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(stdout.contains("sign in to ChatGPT on the Echo screen"), "{stdout}");
            assert_eq!(fixture.lines("sleeps"), ["3", "3", "3"], "only the Wi-Fi retries wait");
            assert_eq!(fixture.lines("prompts").len(), answers.len());
            assert!(
                fixture
                    .lines("prompts")
                    .last()
                    .is_some_and(|prompt| prompt.contains("resume"))
            );
            let operations: Vec<_> = fixture.calls("setup")?.iter().map(|call| call[..2].join(" ")).collect();
            let mut expected = vec!["wifi status", "status --json", "install --from-dir"];
            expected.extend(["wifi status"; 4]);
            if !on_screen {
                expected.push("wifi join");
            }
            expected.extend(["status --json", "install --from-dir", "status --json"]);
            assert_eq!(operations, expected);
            assert_eq!(stdout.contains("Wi-Fi: connected to Home."), on_screen, "{stdout}");
            assert_password_absent(&fixture.0, &output)?;
        }
    }
    Ok(())
}

fn status(current: &str) -> Value {
    json!({"out": json!({"type":"result", "command":"status", "versions":{"current":current},
        "process":"running", "process_user":"nobody", "hassmic_link":"connected", "auth_mode":"api_key"}).to_string()})
}

/// An Echo that already runs another release is updated, not installed: from the status read before setup, or,
/// when that read failed, after install refuses the other version. Without -Config the update keeps the Echo's
/// config; a -Config file replaces it with --force. Either way an API-key config asks for no ChatGPT sign-in:
/// the installed one from status, or the -Config file.
#[test]
fn t3_quickstart_updates_an_echo_that_runs_another_release() -> Result {
    for shell in SHELLS {
        for status_read in [true, false] {
            let fixture = Fixture::new()?;
            let config = fixture.path(CONFIG);
            let mut args = vec!["-ReleaseDir".to_owned(), fixture.path("release")];
            if !status_read {
                fs::write(&config, "[live]\r\nmode = \"api_key\"\r\n")?;
                args.extend(["-Config".to_owned(), config.clone()]);
            }
            // A status read that fails sends setup to install first; its refusal makes it read status again.
            let (statuses, install) = if status_read {
                (json!([status("0.1.0"), status("0.2.0")]), json!([]))
            } else {
                let refused = json!([{"err": MISMATCH, "code": 1}]);
                (
                    json!([{"out": "not json"}, status("0.1.0"), status("0.1.0"), status("0.2.0")]),
                    refused,
                )
            };
            fixture.replies(&json!({
                "devices": [devices(DEVICE)],
                "wifi-status": [wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))],
                "install": install,
                "update": [{"out": "Echo 0.2.0 updated."}],
                "status": statuses,
            }))?;
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let output = fixture.run(shell, false, true, &args, &[])?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(
                code(&output),
                Some(0),
                "{stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(stdout.contains("Updating the Echo from 0.1.0 to 0.2.0."), "{stdout}");
            assert_eq!(stdout.contains("The -Config file replaces"), !status_read, "{stdout}");
            assert!(stdout.contains("When asked, approve any Port OS code"), "{stdout}");
            assert!(!stdout.contains("ChatGPT"), "{stdout}");
            assert!(stdout.contains("Echo 0.2.0 is running as nobody"), "{stdout}");
            let calls = fixture.calls("setup")?;
            let operations: Vec<_> = calls.iter().map(|call| call[..2].join(" ")).collect();
            let mut expected = vec!["wifi status", "status --json"];
            if !status_read {
                expected.extend(["install --from-dir", "status --json", "status --json"]);
            }
            expected.extend(["update --from-dir", "status --json"]);
            assert_eq!(operations, expected);
            let update = calls.iter().find(|call| call[0] == "update").ok_or("no update")?;
            let adb = fixture.path("bin\\adb.exe");
            let tail = if status_read {
                vec!["--adb", &adb]
            } else {
                vec!["--config", &config, "--force", "--adb", &adb]
            };
            assert_eq!(update[3..], tail, "only a -Config file replaces the installed config");
            assert_eq!(fixture.lines("prompts"), Vec::<String>::new());
        }
    }
    Ok(())
}

/// Nobody said "Computer" before the deadline: the quickstart says the install itself is done and still offers
/// the resume. A declined resume exits 3, as echo-setup did.
#[test]
fn t3_quickstart_says_the_install_is_done_when_no_wake_was_heard() -> Result {
    let unheard = "echo-setup: setup_wake_unheard. The Echo is installed and running, but no \"Computer\" was heard.";
    for shell in SHELLS {
        let fixture = Fixture::new()?;
        fixture.replies(&json!({
            "devices": [devices(DEVICE)],
            "wifi-status": [wifi(&json!({"ok":true, "ssid":"Home", "reachable":true}))],
            "install": [{"err": unheard, "code": 3}],
            "status": [status("0.2.0")],
        }))?;
        let output = fixture.run(shell, false, true, &["-ReleaseDir", &fixture.path("release")], &["n"])?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(code(&output), Some(3), "{stdout}");
        assert!(stdout.contains("The install itself is done"), "{stdout}");
        let prompts = fixture.lines("prompts");
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("resume"), "{prompts:?}");
        let operations: Vec<_> = fixture.calls("setup")?.iter().map(|call| call[..2].join(" ")).collect();
        assert_eq!(
            operations,
            ["wifi status", "status --json", "install --from-dir", "wifi status"]
        );
    }
    Ok(())
}
