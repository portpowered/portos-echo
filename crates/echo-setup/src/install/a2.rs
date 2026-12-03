//! Host-side orchestration for the Android install transaction.
use super::{Scratch, clean_stage, guide_installed};
use crate::{
    Cancellation, Failure, Result,
    adb::Adb,
    cli::{InstallPath, Options, ReclaimCaches},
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
        resume_for_install(&adb, (scratch, input), (options, deadline), &mut instruct, cancelled).await?
    } else {
        let bundle = input.ok_or(Failure("invalid_bundle"))?;
        fresh(&mut adb, scratch, bundle, options.config.as_deref(), policy, deadline).await?;
        (bundle.version.clone(), bundle.native)
    };
    if options.force || key.is_some() {
        configure_private(&adb, scratch, options, key, deadline).await?;
    }
    startup(&adb, &version, deadline).await?;
    if native {
        prepare_screen(&adb, deadline, cancelled).await?;
    }
    instruct("3. Complete ChatGPT sign-in, then Port OS linking when required.")?;
    let wake = || instruct("4. Say Computer. Confirm a fresh wake and run doctor.");
    guide_installed(&adb, ("", None), (None, &version), options, (present, wake), cancelled).await?;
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
    config: Option<&Path>,
    policy: Option<Vec<u8>>,
    deadline: Instant,
) -> Result<()> {
    let boot = boot_id(adb).await?;
    activate(adb, scratch, bundle, config, policy).await?;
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
pub(crate) fn repair_probe() -> String {
    let digests: Vec<_> = echo_contracts::a2::REPAIRABLE_HOOK_SHA256
        .iter()
        .map(|digest| format!("{digest}*"))
        .collect();
    let digests = digests.join("|");
    format!(
        "h=/system/etc/init/portos-echo.rc; i=/data/local/echo/bin/.install; \
        test ! -L \"$h\" && test -f \"$h\" || {{ echo installed; exit 0; }}; \
        case \"$(sha256sum < \"$h\")\" in {digests}) ;; *) echo installed; exit 0;; esac; \
        if test -e /data/local/echo/bin/previous || test -L /data/local/echo/bin/previous \
        || test -e \"$i/previous.sha256\" || ! grep -q '\"previous_release\":null' \"$i/receipt.json\"; \
        then echo installed; else echo repairable; fi"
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
    config: Option<&Path>,
    policy: Option<Vec<u8>>,
) -> Result<()> {
    let policy = policy.ok_or(Failure("magiskpolicy_download_failed"))?;
    if bundle.native {
        let stage = create_stage(adb, scratch).await?;
        let result = async {
            super::stage::native(adb, &bundle.root, &scratch.0, &stage, Some(&policy), config).await?;
            run_installer(adb, &stage).await
        }
        .await;
        return clean_stage(adb, &stage).await.and(result);
    }
    let local_tool = scratch.0.join("magiskpolicy");
    fs::write(&local_tool, policy).map_err(|_| Failure("temporary_files_failed"))?;
    let stage = create_stage(adb, scratch).await?;
    let result = prepare_install(adb, bundle, &stage, (&local_tool, config)).await;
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
    (tool, config): (&Path, Option<&Path>),
) -> Result<()> {
    adb.push(&bundle.root, &format!("{stage}/bundle")).await?;
    adb.push(tool, &format!("{stage}/magiskpolicy")).await?;
    if let Some(config) = config {
        adb.push(config, &format!("{stage}/bundle/.host-config")).await?;
    }
    run_installer(adb, stage).await
}

async fn run_installer(adb: &Adb, stage: &str) -> Result<()> {
    let bundle = format!("{stage}/bundle");
    let output = adb
        .shell(&format!(
            "set -e; chmod 700 '{stage}/magiskpolicy'; chmod 755 '{bundle}/bin/echo-bridge'; \
        '{bundle}/bin/echo-bridge' install --magiskpolicy '{stage}/magiskpolicy' --stage '{bundle}' --host-stage --no-reboot"
        ))
        .await
        .map_err(|_| Failure("a2_install_failed"))?;
    if output == "echo-bridge install: installed\n" {
        return Ok(());
    }
    Err(Failure("a2_install_failed"))
}

pub(super) async fn update(
    adb: &Adb,
    scratch: &Scratch,
    bundle: &OfflineBundle,
    options: &Options,
    key: Option<&Secret<String>>,
    setup: (impl FnMut(&Prompt) -> Result<()>, impl FnMut() -> Result<()>),
    cancelled: &Cancellation,
) -> Result<String> {
    cancelled.until(async { Ok(()) }).await?;
    if adb.owner() != InstallPath::A2 {
        return Err(Failure("native_update_requires_owner"));
    }
    require_root(adb).await?;
    let deadline = deadline(options)?;
    if key.is_some() {
        let connection = crate::setup::InstalledConnection::selected(adb.clone(), deadline, None, None).await?;
        if connection.auth_mode() != super::api_key::AuthMode::ApiKey {
            return Err(Failure("api_key_mode_required"));
        }
    }
    let stage = create_stage(adb, scratch).await?;
    let operation = apply_update(adb, bundle, scratch, &stage).await;
    clean_stage(adb, &stage).await.and(operation)?;
    if key.is_some() {
        configure_private(adb, scratch, options, key, deadline).await?;
    }
    resume_supervisor(adb).await?;
    started(adb, &bundle.version, deadline).await?;
    guide_installed(adb, ("", None), (None, &bundle.version), options, setup, cancelled).await?;
    Ok(bundle.version.clone())
}

async fn apply_update(adb: &Adb, bundle: &OfflineBundle, scratch: &Scratch, stage: &str) -> Result<()> {
    let staged = format!("{stage}/bundle");
    if bundle.native {
        super::stage::native(adb, &bundle.root, &scratch.0, stage, None, None).await?;
    } else {
        adb.push(&bundle.root, &staged).await?;
        adb.shell(&format!("chmod 755 '{staged}/bin/echo-bridge'")).await?;
    }
    let (success, output) = adb.script(&format!("update {staged}")).await?;
    if success
        && (output == format!("parked {}\n", bundle.version) || output == format!("unchanged {}\n", bundle.version))
    {
        return Ok(());
    }
    Err(Failure("a2_update_failed"))
}

pub(crate) async fn lifecycle(adb: &mut Adb, options: &Options, operation: &str) -> Result<()> {
    require_root(adb).await?;
    let deadline = deadline(options)?;
    let before = boot_id(adb).await?;
    let failure = if operation == "rollback" {
        Failure("rollback_failed")
    } else {
        Failure("uninstall_failed")
    };
    let (success, output) = adb.script(operation).await?;
    if !success {
        return Err(failure);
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
    let _ = tokio::time::timeout(Duration::from_secs(10), adb.shell("reboot")).await;
    rebooted(adb, &before, deadline).await?;
    let (success, receipt) = adb.script("finish-retirement").await?;
    if !success || receipt != "retired\n" || adb.installed_owner().await? != InstallPath::Legacy {
        return Err(failure);
    }
    Ok(())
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

    fn probe(root: &Path, hook: &str, receipt: &str, previous: bool) -> Outcome<String> {
        let _ = fs::remove_dir_all(root);
        fs::create_dir_all(root.join("system/etc/init"))?;
        fs::create_dir_all(root.join("data/local/echo/bin/.install"))?;
        fs::write(root.join("system/etc/init/portos-echo.rc"), hook)?;
        fs::write(root.join("data/local/echo/bin/.install/receipt.json"), receipt)?;
        if previous {
            fs::write(root.join("data/local/echo/bin/previous"), b"retained")?;
        }
        let root = root.to_str().ok_or("fixture path")?;
        let script = super::repair_probe()
            .replace("/system/", &format!("{root}/system/"))
            .replace("/data/", &format!("{root}/data/"));
        let output = Command::new("/bin/sh").arg("-c").arg(script).output()?;
        assert!(output.status.success());
        Ok(String::from_utf8(output.stdout)?)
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
            assert_eq!(probe(&root, hook, receipt, previous)?, expected);
        }
        fs::remove_dir_all(&root)?;
        Ok(())
    }
}
