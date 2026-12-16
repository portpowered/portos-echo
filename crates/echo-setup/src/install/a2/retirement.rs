//! Rollback to the fork and uninstall: the installed `bin/boot` retires A2,
//! the Echo reboots, and `finish-retirement` verifies and cleans up.
use super::{boot_id, deadline, rebooted, require_root, resume_supervisor, started};
use crate::{
    Failure, Result,
    adb::{Adb, a2_command},
    cli::{InstallPath, Options},
};
use std::time::Duration;
use tokio::time::Instant;

/// Prints the command whose retirement waits for its reboot, else `none`.
/// It matches the receipt bytes the native installer writes (pinned by its
/// lifecycle tests); `finish-retirement` still verifies the whole record.
const PROBE: &str = r#"r=/data/local/echo/bin/.install/receipt.json; test ! -L "$r" && test -f "$r" || { echo none; exit 0; }; p='"phase":"applying","operation":'; case "$(cat "$r")" in *"$p"'"uninstall","in_flight":"retire",'*',"purge":true}') echo 'uninstall --purge';; *"$p"'"uninstall","in_flight":"retire",'*'}}}') echo uninstall;; *"$p"'"rollback","in_flight":"retire",'*'}}}') echo rollback;; *) echo none;; esac"#;

pub(crate) async fn lifecycle(adb: &mut Adb, options: &Options, operation: &str) -> Result<()> {
    require_root(adb).await?;
    let deadline = deadline(options)?;
    let before = boot_id(adb).await?;
    let failure = failure(operation);
    let (success, output, diagnostic) = adb.shell_diagnosed(&a2_command(operation)).await?;
    if !success {
        return Err(installer_failure([&output, &diagnostic], failure));
    }
    if let Some(version) = output.strip_prefix("parked ").and_then(|line| line.strip_suffix('\n')) {
        if operation != "rollback" || crate::version::normalized(version).as_deref() != Some(version) {
            return Err(failure);
        }
        resume_supervisor(adb).await?;
        return started(adb, version, deadline).await;
    }
    if output != "reboot to finish retirement\n" {
        return Err(failure);
    }
    reboot(adb, &before, deadline).await?;
    finish(adb, failure, deadline).await
}

/// Resumes a retirement this same command started and that did not finish,
/// for example after an interrupted reboot. A pending receipt of another
/// operation, or one the probe cannot match, keeps `a2_owner_unverified`, and
/// `finish-retirement` refuses any record it cannot verify (ADR 0041).
pub(crate) async fn resume_retirement(adb: &mut Adb, options: &Options, operation: &str) -> Result<()> {
    if adb.shell(PROBE).await? != format!("{operation}\n") {
        return Err(Failure("a2_owner_unverified"));
    }
    adb.set_a2();
    require_root(adb).await?;
    let deadline = deadline(options)?;
    finish(adb, failure(operation), deadline).await
}

fn failure(operation: &str) -> Failure {
    if operation == "rollback" {
        Failure("rollback_failed")
    } else {
        Failure("uninstall_failed")
    }
}

/// Finishes a retirement waiting for its reboot. A boot that still ran A2 (no
/// reboot yet, or a retiring hook init loaded) gets one more reboot.
async fn finish(adb: &mut Adb, failure: Failure, deadline: Instant) -> Result<()> {
    match finish_once(adb, failure).await {
        Err(Failure("a2_retirement_reboot_pending")) => {
            let before = boot_id(adb).await?;
            reboot(adb, &before, deadline).await?;
            finish_once(adb, failure).await
        }
        outcome => outcome,
    }
}

async fn finish_once(adb: &mut Adb, failure: Failure) -> Result<()> {
    let (success, receipt, diagnostic) = adb.shell_diagnosed(&a2_command("finish-retirement")).await?;
    if !success || receipt != "retired\n" {
        return Err(installer_failure([&receipt, &diagnostic], failure));
    }
    if adb.installed_owner().await? != InstallPath::Legacy {
        return Err(failure);
    }
    Ok(())
}

async fn reboot(adb: &Adb, before: &str, deadline: Instant) -> Result<()> {
    // Reboot may close adb before returning.
    let _ = tokio::time::timeout(Duration::from_secs(10), adb.shell("reboot")).await;
    rebooted(adb, before, deadline).await
}

/// Maps the native installer's last diagnostic line, on either stream, to a
/// fixed category when the owner can act on it; anything else is `fallback`.
pub(super) fn installer_failure(streams: [&str; 2], fallback: Failure) -> Failure {
    for stream in streams {
        match stream.lines().last().map(str::trim_end) {
            Some("echo-bridge install: incompatible screen APK signer") => {
                return Failure("a2_screen_signer_incompatible");
            }
            Some(
                "echo-bridge install: reboot into the restored install before finishing"
                | "echo-bridge install: init loaded the retiring A2 hook; reboot again before finishing",
            ) => {
                return Failure("a2_retirement_reboot_pending");
            }
            Some("echo-bridge install: no stable A2 release to retain") => {
                return Failure("a2_update_no_stable_release");
            }
            Some("echo-bridge install: requested version is not the stable installed release") => {
                return Failure("a2_update_version_not_stable");
            }
            Some("echo-bridge install: different release has an identical executable") => {
                return Failure("a2_update_identical_executable");
            }
            _ => (),
        }
    }
    fallback
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, process::Command};

    type Outcome<T = ()> = Result<T, Box<dyn std::error::Error>>;

    const PENDING: &str = r#"{"version":1,"phase":"applying","operation":"OP","in_flight":"retire","completed":["boot_services","init_hook","policy","mounts","boot_effects"],"current_release":"0.2.1","previous_release":null,"fork":{"hook_present":true,"services":{"hassmic":"running","hassmic_fw":"stopped"}}"#;

    fn probe(receipt: Option<&str>) -> Outcome<String> {
        let root = std::env::temp_dir().join(format!("echo-setup-retirement-probe-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let install = root.join("data/local/echo/bin/.install");
        fs::create_dir_all(&install)?;
        if let Some(receipt) = receipt {
            fs::write(install.join("receipt.json"), receipt)?;
        }
        let script = super::PROBE.replace("/data/", &format!("{}/data/", root.to_str().ok_or("fixture path")?));
        let output = Command::new("/bin/sh").arg("-c").arg(script).output()?;
        fs::remove_dir_all(&root)?;
        assert!(output.status.success());
        Ok(String::from_utf8(output.stdout)?)
    }

    #[test]
    fn a2_retirement_probe_names_only_a_pending_retirement() -> Outcome {
        let pending = |operation: &str, tail: &str| PENDING.replace("OP", operation) + tail;
        let active = pending("install", "}")
            .replace("applying", "active")
            .replace(r#""in_flight":"retire""#, r#""in_flight":null"#);
        for (receipt, expected) in [
            (Some(pending("uninstall", "}")), "uninstall\n"),
            (Some(pending("uninstall", r#","purge":true}"#)), "uninstall --purge\n"),
            (Some(pending("rollback", "}")), "rollback\n"),
            // A boot-image-policy model (cronos) records its policy owner before `fork`.
            (
                Some(pending("uninstall", "}").replace(r#","fork""#, r#","policy":"boot_image","fork""#)),
                "uninstall\n",
            ),
            (Some(pending("update", "}")), "none\n"),
            (
                Some(pending("uninstall", "}").replace("retire\"", "policy\"")),
                "none\n",
            ),
            (Some(active), "none\n"),
            (Some("{".to_owned()), "none\n"),
            (None, "none\n"),
        ] {
            assert_eq!(probe(receipt.as_deref())?, expected);
        }
        Ok(())
    }
}
