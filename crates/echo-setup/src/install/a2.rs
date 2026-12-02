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
        resume_for_install(&adb, input, options, &mut instruct, cancelled).await?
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
    input: Option<&OfflineBundle>,
    options: &Options,
    instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &Cancellation,
) -> Result<(String, bool)> {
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
