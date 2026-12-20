//! Host-side orchestration for the Android install transaction.
use super::{Scratch, clean_stage, guide_installed};
use crate::{
    Cancellation, Failure, Result,
    adb::Adb,
    cli::{InstallPath, Options, ReclaimCaches, SignIn, UntestedBoard},
    integrity::OfflineBundle,
    setup::Prompt,
};
use echo_contracts::secret::Secret;
use std::{fs, path::Path, time::Duration};
use tokio::time::Instant;

const LOCAL: &str = "/data/local";
const PROTECTED_LOCAL: &str =
    "test ! -L /data/local; case \"$(stat -c %u:%g:%a /data/local)\" in 0:0:751|0:0:755) ;; *) exit 1;; esac";
const ROOTED: &str = "id -ru && id -u";
const BOOT_ID: &str = "cat /proc/sys/kernel/random/boot_id";
const WAIT: Duration = Duration::from_millis(250);

mod network;
mod retirement;
mod update;
pub(crate) use network::hand_over;
use network::resumed;
use retirement::installer_failure;
pub(crate) use retirement::{lifecycle, resume_retirement};
pub(super) use update::update;

pub(super) async fn install(
    mut adb: Adb,
    owner: InstallPath,
    (scratch, input): (&Scratch, Option<&OfflineBundle>),
    options: &Options,
    (key, policy): (Option<&Secret<String>>, Option<Vec<u8>>),
    (present, mut instruct): (impl FnMut(&Prompt) -> Result<()>, impl FnMut(&str) -> Result<()>),
    cancelled: &Cancellation,
) -> Result<String> {
    instruct("1. Verify the release and select one rooted Echo.")?;
    let deadline = deadline(options)?;
    instruct("2. Stage and install A2, then wait for reboot.")?;
    let (version, native) = if owner == InstallPath::A2 {
        let installed = resume_for_install(&adb, (scratch, input), (options, deadline), &mut instruct, cancelled).await;
        resumed(&adb, installed).await?
    } else {
        let bundle = input.ok_or(Failure("invalid_bundle"))?;
        fresh(&mut adb, scratch, bundle, options, policy, deadline).await?;
        (bundle.version.clone(), bundle.native)
    };
    // The supervisor may be parked from here until the account owner starts
    // the core, so a cancellation in this stretch resumes it.
    let setup = async {
        if options.force || key.is_some() {
            configure_private(&adb, scratch, options, key, deadline).await?;
        }
        local_time(
            &adb,
            &version,
            deadline,
            crate::lifecycle::ProcessCheck::Installed,
            &mut instruct,
        )
        .await?;
        // The bundle's packs go on before setup takes the screen, so even an Echo
        // that never had Wi-Fi shows its character.
        super::packs::seed(&adb, input, deadline, cancelled).await?;
        if native {
            prepare_screen(&adb, deadline, cancelled).await?;
        }
        network::require_egress(&adb, deadline, cancelled).await?;
        instruct(if options.sign_in == SignIn::Host {
            "3. Complete ChatGPT sign-in, then Port OS linking when required."
        } else {
            "3. Finish setup on the Echo screen: tap Sign in for ChatGPT and use its code, then link Port OS when asked."
        })?;
        let wake = || instruct("4. Say Computer, pause, then ask a question. Wait for a played reply before doctor.");
        guide_installed(&adb, ("", None), (None, &version), options, (present, wake), cancelled).await
    }
    .await;
    resumed(&adb, setup).await?;
    let doctor = cancelled.until(crate::doctor::selected(&adb)).await?;
    if native && !options.json {
        instruct(&crate::doctor::summary(doctor.0))?;
    }
    if !doctor.0.iter().all(|check| *check) {
        return Err(Failure("a2_doctor_failed"));
    }
    Ok(version)
}

async fn resume_for_install(
    adb: &Adb,
    (scratch, input): (&Scratch, Option<&OfflineBundle>),
    (options, deadline): (&Options, Instant),
    instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &Cancellation,
) -> Result<(String, bool)> {
    if let Some(bundle) = repairable(adb, input).await? {
        repair_release(adb, scratch, bundle, deadline).await?;
        return Ok((bundle.version.clone(), bundle.native));
    }
    let installed = resume(adb, input).await?;
    if options.reclaim_caches == ReclaimCaches::Requested {
        super::disk_preflight::free(adb, options, cancelled).await?;
        super::reclaim::run(adb, instruct, cancelled).await?;
        super::disk_preflight::free(adb, options, cancelled).await?;
    }
    Ok(installed)
}

async fn fresh(
    adb: &mut Adb,
    scratch: &Scratch,
    bundle: &OfflineBundle,
    options: &Options,
    policy: Option<Vec<u8>>,
    deadline: Instant,
) -> Result<()> {
    let boot = boot_id(adb).await?;
    activate(adb, scratch, bundle, options, policy).await?;
    adb.set_a2();
    // The boot owner acknowledges the park on reboot before account setup.
    if !adb.script("request-park").await?.0 {
        return Err(Failure("stop_failed"));
    }
    // Reboot may close adb before returning. Confirm a new completed boot on the retained device.
    let _ = tokio::time::timeout(Duration::from_secs(10), adb.shell("reboot")).await;
    rebooted(adb, &boot, deadline).await
}

/// Prints `repairable` only for an A2 release that never ran: its init hook is
/// one `bin/boot` could not start from, and it kept no previous release.
/// A hook nothing can hash reads as installed.
pub(crate) fn repair_probe() -> String {
    let digests: Vec<_> = echo_contracts::a2::REPAIRABLE_HOOK_SHA256
        .iter()
        .map(|digest| format!("{digest}*"))
        .collect();
    let digests = digests.join("|");
    format!(
        "h=/system/etc/init/portos-echo.rc; i=/data/local/echo/bin/.install; {}\
        test ! -L \"$h\" && test -f \"$h\" || {{ echo installed; exit 0; }}; \
        case \"$(sha256sum < \"$h\")\" in {digests}) ;; *) echo installed; exit 0;; esac; \
        if test -e /data/local/echo/bin/previous || test -L /data/local/echo/bin/previous \
        || test -e \"$i/previous.sha256\" || ! grep -q '\"previous_release\":null' \"$i/receipt.json\"; \
        then echo installed; else echo repairable; fi",
        crate::adb::a2_sha256()
    )
}

/// The bundle replaces the installed release in place when that release never
/// ran. Every other installed state resumes through its own `bin/boot`.
async fn repairable<'a>(adb: &Adb, input: Option<&'a OfflineBundle>) -> Result<Option<&'a OfflineBundle>> {
    let Some(bundle) = input else {
        return Ok(None);
    };
    match adb.shell(&repair_probe()).await?.as_str() {
        "installed\n" => return Ok(None),
        "repairable\n" => (),
        _ => return Err(Failure("a2_owner_unverified")),
    }
    Ok((owner_version(adb).await? != bundle.version).then_some(bundle))
}

/// Mirrors a fresh install: the staged release replaces the one that never
/// ran, then the park request and reboot start it from init.
async fn repair_release(adb: &Adb, scratch: &Scratch, bundle: &OfflineBundle, deadline: Instant) -> Result<()> {
    let boot = boot_id(adb).await?;
    let stage = create_stage(adb, scratch).await?;
    let staged = format!("{stage}/bundle");
    let result = async {
        if bundle.native {
            super::stage::native(adb, &bundle.root, &scratch.0, &stage, None, None).await?;
        } else {
            adb.push(&bundle.root, &staged).await?;
        }
        let output = adb
            .shell(&format!(
                "set -e; chmod 755 '{staged}/bin/echo-bridge'; \
                '{staged}/bin/echo-bridge' install --repair --stage '{staged}' --host-stage --no-reboot"
            ))
            .await
            .map_err(|_| Failure("a2_install_failed"))?;
        if output == "echo-bridge install: repaired\n" {
            Ok(())
        } else {
            Err(Failure("a2_install_failed"))
        }
    }
    .await;
    clean_stage(adb, &stage).await.and(result)?;
    if !adb.script("request-park").await?.0 {
        return Err(Failure("stop_failed"));
    }
    let _ = tokio::time::timeout(Duration::from_secs(10), adb.shell("reboot")).await;
    rebooted(adb, &boot, deadline).await
}

pub(super) async fn require_root(adb: &Adb) -> Result<()> {
    if adb.shell(ROOTED).await?.trim() == "0\n0" {
        Ok(())
    } else {
        Err(Failure("a2_root_required"))
    }
}

async fn resume(adb: &Adb, input: Option<&OfflineBundle>) -> Result<(String, bool)> {
    let installed = owner_version(adb).await?;
    let native = match adb
        .shell("if test -f /data/local/echo/bin/echo-screen.apk; then echo 1; else echo 2; fi")
        .await?
        .as_str()
    {
        "1\n" => false,
        "2\n" => true,
        _ => return Err(Failure("a2_owner_unverified")),
    };
    if input.is_some_and(|bundle| bundle.version != installed || bundle.native != native) {
        return Err(Failure("a2_version_mismatch"));
    }
    Ok((installed, native))
}

async fn prepare_screen(adb: &Adb, deadline: Instant, cancelled: &Cancellation) -> Result<()> {
    crate::setup::stop(adb, deadline).await?;
    cancelled.until(crate::setup::screen_ready(adb, deadline)).await?;
    // The account owner stays responsible for starting the core after sign-in.
    Ok(())
}

async fn resume_supervisor(adb: &Adb) -> Result<()> {
    if adb.script("start").await?.0 {
        Ok(())
    } else {
        Err(Failure("setup_account_unsettled"))
    }
}

async fn activate(
    adb: &Adb,
    scratch: &Scratch,
    bundle: &OfflineBundle,
    options: &Options,
    policy: Option<Vec<u8>>,
) -> Result<()> {
    let policy = policy.ok_or(Failure("magiskpolicy_download_failed"))?;
    let config = options.config.as_deref();
    if bundle.native {
        let stage = create_stage(adb, scratch).await?;
        let result = async {
            super::stage::native(adb, &bundle.root, &scratch.0, &stage, Some(&policy), config).await?;
            run_installer(adb, &stage, options.untested_board).await
        }
        .await;
        return clean_stage(adb, &stage).await.and(result);
    }
    let local_tool = scratch.0.join("magiskpolicy");
    fs::write(&local_tool, policy).map_err(|_| Failure("temporary_files_failed"))?;
    let stage = create_stage(adb, scratch).await?;
    let result = prepare_install(adb, bundle, &stage, (&local_tool, options)).await;
    clean_stage(adb, &stage).await.and(result)
}

async fn create_stage(adb: &Adb, scratch: &Scratch) -> Result<String> {
    let name = scratch
        .0
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Failure("temporary_files_failed"))?;
    let stage = format!("{LOCAL}/{name}");
    adb.shell(&format!("set -e; {PROTECTED_LOCAL}; umask 077; mkdir '{stage}'"))
        .await
        .map_err(|_| Failure("a2_stage_failed"))?;
    Ok(stage)
}

async fn prepare_install(
    adb: &Adb,
    bundle: &OfflineBundle,
    stage: &str,
    (tool, options): (&Path, &Options),
) -> Result<()> {
    adb.push(&bundle.root, &format!("{stage}/bundle")).await?;
    adb.push(tool, &format!("{stage}/magiskpolicy")).await?;
    if let Some(config) = &options.config {
        adb.push(config, &format!("{stage}/bundle/.host-config")).await?;
    }
    run_installer(adb, stage, options.untested_board).await
}

async fn run_installer(adb: &Adb, stage: &str, untested: UntestedBoard) -> Result<()> {
    let bundle = format!("{stage}/bundle");
    let board = super::board::flag(untested);
    let output = adb
        .shell(&format!(
            "set -e; chmod 700 '{stage}/magiskpolicy'; chmod 755 '{bundle}/bin/echo-bridge'; \
        '{bundle}/bin/echo-bridge' install --magiskpolicy '{stage}/magiskpolicy' --stage '{bundle}' --host-stage --no-reboot{board}"
        ))
        .await
        .map_err(|_| Failure("a2_install_failed"))?;
    if output == "echo-bridge install: installed\n" {
        return Ok(());
    }
    Err(Failure("a2_install_failed"))
}

fn deadline(options: &Options) -> Result<Instant> {
    Instant::now()
        .checked_add(Duration::from_secs(options.timeout_seconds))
        .ok_or(Failure("setup_timeout"))
}

async fn boot_id(adb: &Adb) -> Result<String> {
    let value = adb.shell(BOOT_ID).await?;
    let id = value.trim();
    if id.len() != 36 || !id.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-') {
        return Err(Failure("a2_boot_unconfirmed"));
    }
    Ok(id.to_owned())
}

async fn rebooted(adb: &Adb, before: &str, deadline: Instant) -> Result<()> {
    tokio::time::timeout_at(deadline, async {
        loop {
            if boot_id(adb).await.is_ok_and(|id| id != before)
                && adb
                    .shell("getprop sys.boot_completed")
                    .await
                    .is_ok_and(|value| value == "1\n")
            {
                return;
            }
            tokio::time::sleep(WAIT).await;
        }
    })
    .await
    .map_err(|_| Failure("a2_boot_timeout"))
}

async fn owner_version(adb: &Adb) -> Result<String> {
    let (success, output) = adb.script("owner").await?;
    let version = output.trim_end_matches('\n');
    if success && crate::version::normalized(version).as_deref() == Some(version) {
        Ok(version.to_owned())
    } else {
        Err(Failure("a2_owner_unverified"))
    }
}

pub(crate) async fn started(adb: &Adb, version: &str, deadline: Instant) -> Result<()> {
    wait_for_process(adb, version, deadline, crate::lifecycle::ProcessCheck::Running).await
}

pub(crate) async fn startup(adb: &Adb, version: &str, deadline: Instant) -> Result<()> {
    wait_for_process(adb, version, deadline, crate::lifecycle::ProcessCheck::Installed).await
}

/// Waits for `version` as `check` asks, then gives the Echo this PC's time
/// zone (timezone.rs) before its packs are seeded and its screen is prepared,
/// so the screen's clock shows local time.
pub(super) async fn local_time(
    adb: &Adb,
    version: &str,
    deadline: Instant,
    check: crate::lifecycle::ProcessCheck,
    instruct: impl FnOnce(&str) -> Result<()>,
) -> Result<()> {
    wait_for_process(adb, version, deadline, check).await?;
    super::timezone::apply(adb, instruct).await;
    Ok(())
}

async fn wait_for_process(
    adb: &Adb,
    version: &str,
    deadline: Instant,
    check: crate::lifecycle::ProcessCheck,
) -> Result<()> {
    tokio::time::timeout_at(deadline, async {
        loop {
            match crate::lifecycle::require_process(adb, check, Some(version)).await {
                Err(Failure("start_failed")) => tokio::time::sleep(WAIT).await,
                outcome => return outcome,
            }
        }
    })
    .await
    .map_err(|_| Failure("a2_boot_timeout"))?
}

async fn configure_private(
    adb: &Adb,
    scratch: &Scratch,
    options: &Options,
    key: Option<&Secret<String>>,
    deadline: Instant,
) -> Result<()> {
    crate::setup::stop(adb, deadline).await?;
    if options.force {
        let path = options.config.as_deref().ok_or(Failure("config_unreadable"))?;
        let file = fs::File::open(path).map_err(|_| Failure("config_unreadable"))?;
        let stage = create_stage(adb, scratch).await?;
        let result = super::stage::configure(adb, path, file, &stage).await;
        clean_stage(adb, &stage).await.and(result)?;
    }
    if let Some(key) = key {
        let connection = crate::setup::InstalledConnection::selected(adb.clone(), deadline, None, None).await?;
        connection.install_api_key("", key).await?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, path::Path, process::Command};

    /// The hook the first A2 releases wrote, which init could not start.
    const PRIOR_HOOK: &str = concat!(
        "service portos_echo_fw /data/local/echo/bin/boot boot firewall\n",
        "    disabled\n    seclabel u:r:su:s0\non boot\n    start portos_echo_fw\n",
        "service portos_echo /data/local/echo/bin/boot boot run\n",
        "    disabled\n    seclabel u:r:su:s0\non property:sys.boot_completed=1\n    start portos_echo\n",
    );
    const RECEIPT: &str = r#"{"version":1,"current_release":"0.2.0","previous_release":null}"#;

    type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

    /// With `boot`, the probe runs as on Android 7.1: no sha256sum on PATH,
    /// and that script installed as `bin/boot`, owned by root as the shim says.
    fn probe(root: &Path, hook: &str, receipt: &str, previous: bool, boot: Option<&str>) -> Outcome<String> {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let _ = fs::remove_dir_all(root);
        fs::create_dir_all(root.join("system/etc/init"))?;
        fs::create_dir_all(root.join("data/local/echo/bin/.install"))?;
        fs::write(root.join("system/etc/init/portos-echo.rc"), hook)?;
        fs::write(root.join("data/local/echo/bin/.install/receipt.json"), receipt)?;
        if previous {
            fs::write(root.join("data/local/echo/bin/previous"), b"retained")?;
        }
        let mut command = Command::new("/bin/sh");
        let mut shim = "";
        if let Some(boot) = boot {
            let tools = root.join("android-7.1-tools");
            fs::create_dir(&tools)?;
            for tool in ["grep", "stat"] {
                symlink(Path::new("/usr/bin").join(tool), tools.join(tool))?;
            }
            command.env("PATH", tools);
            for dir in ["data/local/echo", "data/local/echo/bin"] {
                fs::set_permissions(root.join(dir), fs::Permissions::from_mode(0o755))?;
            }
            fs::write(root.join("data/local/echo/bin/boot"), boot)?;
            fs::set_permissions(root.join("data/local/echo/bin/boot"), fs::Permissions::from_mode(0o755))?;
            shim = r#"stat() { format=$2; shift 2; command stat -c "0:0:${format#%u:%g:}" "$@"; }; "#;
        }
        let root = root.to_str().ok_or("fixture path")?;
        let script = super::repair_probe()
            .replace("/system/", &format!("{root}/system/"))
            .replace("/data/", &format!("{root}/data/"));
        let output = command.arg("-c").arg(format!("{shim}{script}")).output()?;
        assert!(output.status.success());
        Ok(String::from_utf8(output.stdout)?)
    }

    #[test]
    fn a2_repair_probe_hashes_with_the_installed_boot_without_sha256sum() -> Outcome<()> {
        let root = std::env::temp_dir().join(format!("echo-setup-repair-cronos-{}", std::process::id()));
        // The host's sha256sum stands in for `install --sha256`, which
        // echo-bridge-install tests; the real binary refuses anything else.
        let hashing = "#!/bin/sh\n[ \"$*\" = 'install --sha256' ] || exit 2\nexec /usr/bin/sha256sum\n";
        let older = "#!/bin/sh\nexit 2\n";
        let edited = format!("{PRIOR_HOOK}    oneshot\n");
        for (hook, boot, expected) in [
            (PRIOR_HOOK, hashing, "repairable\n"),
            (edited.as_str(), hashing, "installed\n"),
            (PRIOR_HOOK, older, "installed\n"),
        ] {
            assert_eq!(probe(&root, hook, RECEIPT, false, Some(boot))?, expected);
        }
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    fn a2_repair_probe_accepts_only_a_release_that_never_ran() -> Outcome<()> {
        let root = std::env::temp_dir().join(format!("echo-setup-repair-probe-{}", std::process::id()));
        let edited = format!("{PRIOR_HOOK}    oneshot\n");
        let ran = RECEIPT.replace("null", "\"0.1.0\"");
        for (hook, receipt, previous, expected) in [
            (PRIOR_HOOK, RECEIPT, false, "repairable\n"),
            (edited.as_str(), RECEIPT, false, "installed\n"),
            (PRIOR_HOOK, ran.as_str(), false, "installed\n"),
            (PRIOR_HOOK, RECEIPT, true, "installed\n"),
        ] {
            assert_eq!(probe(&root, hook, receipt, previous, None)?, expected);
        }
        fs::remove_dir_all(&root)?;
        Ok(())
    }
}
