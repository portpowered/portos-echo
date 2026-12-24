//! Stage verified inputs for the selected device installer.
use crate::adb::Adb;
use crate::cli::{InstallPath, Options, ReclaimCaches};
use crate::integrity::{self, OfflineBundle};
use crate::{Failure, Result};
use echo_contracts::secret::Secret;
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) mod a2;
pub mod api_key;
mod board;
pub(crate) mod bridge_config;
mod disk_preflight;
mod packs;
mod policy;
mod reclaim;
mod stage;
mod timezone;

/// The pinned policy digest used in public integrity diagnostics.
pub const POLICY_CHECKSUM_FIX: &str = policy::CHECKSUM_FIX;

const ADAPTER: &str = crate::DEVICE_SCRIPT;
static NONCE: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    #[allow(clippy::disallowed_methods, reason = "Existing host time")]
    fn create() -> Result<Self> {
        let epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Failure("temporary_files_failed"))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "echo-setup-{}-{epoch}-{}",
            std::process::id(),
            NONCE.fetch_add(1, Ordering::Relaxed)
        ));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder
                .mode(0o700)
                .create(&path)
                .map_err(|_| Failure("temporary_files_failed"))?;
        }
        #[cfg(not(unix))]
        builder.create(&path).map_err(|_| Failure("temporary_files_failed"))?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

enum Input {
    Remote(crate::release::Release, OfflineBundle),
    Offline(OfflineBundle),
}

impl Input {
    fn bundle(&self) -> &OfflineBundle {
        match self {
            Self::Remote(_, bundle) | Self::Offline(bundle) => bundle,
        }
    }
}

/// Retain lifecycle mutation ownership on cancellation, then drain setup/stage resources.
/// # Errors
/// Fixed install/setup errors, with cleanup failures taking priority.
pub async fn install(
    options: &Options,
    present: impl FnMut(&crate::setup::Prompt) -> Result<()>,
    ask_wake: impl FnMut() -> Result<()>,
    instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &crate::Cancellation,
) -> Result<String> {
    install_with_policy(options, present, ask_wake, instruct, cancelled, policy::fetch()).await
}

async fn install_with_policy(
    options: &Options,
    present: impl FnMut(&crate::setup::Prompt) -> Result<()>,
    ask_wake: impl FnMut() -> Result<()>,
    mut instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &crate::Cancellation,
    fetch_policy: impl Future<Output = Result<Vec<u8>>>,
) -> Result<String> {
    cancelled.until(async { Ok(()) }).await?;
    let key = local_inputs(options)?;
    let scratch = Scratch::create()?;
    let implicit = can_resume_without_release(options);
    let input = prepared_input(options, &scratch, cancelled, implicit).await?;
    let bundle = input.as_ref().map(Input::bundle);
    let policy = if options.install_path == Some(InstallPath::A2) {
        (Some(cancelled.until(fetch_policy).await?), None)
    } else {
        (None, Some(fetch_policy))
    };
    cancelled.until(async { Ok(()) }).await?;
    let (adb, owner) = selected(options).await?;
    if options.command == "install" {
        board::gate(&adb, options.untested_board).await?;
    }
    kept_config(&adb, options).await?;
    if owner == InstallPath::Legacy
        && !bundle.is_some_and(|bundle| bundle.native)
        && options.install_path != Some(InstallPath::A2)
    {
        return legacy(
            &adb,
            &scratch,
            &input.ok_or(Failure("download_failed"))?,
            options,
            key.as_ref(),
            (present, ask_wake, instruct),
            cancelled,
        )
        .await;
    }
    if options.install_path == Some(InstallPath::Legacy) {
        return Err(Failure("a2_owner_active"));
    }
    if options.command == "update" {
        let release = bundle.ok_or(Failure("invalid_bundle"))?;
        let setup = (present, ask_wake, instruct);
        return a2::update(&adb, &scratch, release, options, key.as_ref(), setup, cancelled).await;
    }
    let staging = input.as_ref().filter(|_| owner != InstallPath::A2);
    let policy = prepare_a2(&adb, staging, options, policy, &mut instruct, cancelled).await?;
    let release = bundle.filter(|_| owner != InstallPath::A2 || !implicit);
    a2::install(
        adb,
        owner,
        (&scratch, release),
        options,
        (key.as_ref(), policy),
        (present, instruct),
        cancelled,
    )
    .await
}

async fn prepare_a2(
    adb: &Adb,
    staging: Option<&Input>,
    options: &Options,
    (mut policy, mut deferred): (Option<Vec<u8>>, Option<impl Future<Output = Result<Vec<u8>>>>),
    instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &crate::Cancellation,
) -> Result<Option<Vec<u8>>> {
    if options.reclaim_caches == ReclaimCaches::Requested
        && staging.is_some()
        && let Some(fetch) = deferred.take()
    {
        policy = Some(cancelled.until(fetch).await?);
    }
    ready_to_install(adb, InstallPath::A2, staging, options, instruct, cancelled).await?;
    match deferred {
        Some(fetch) if adb.owner() != InstallPath::A2 => cancelled.until(fetch).await.map(Some),
        _ => Ok(policy),
    }
}

async fn ready_to_install(
    adb: &Adb,
    path: InstallPath,
    staging: Option<&Input>,
    options: &Options,
    mut instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &crate::Cancellation,
) -> Result<()> {
    match path {
        InstallPath::Legacy => adb.require_legacy().await?,
        InstallPath::A2 => a2::require_root(adb).await?,
    }
    if options.reclaim_caches == ReclaimCaches::Requested && staging.is_some() {
        disk_preflight::free(adb, options, cancelled).await?;
        reclaim::run(adb, &mut instruct, cancelled).await?;
    }
    if options.command == "install"
        && let Some(input) = staging
    {
        disk_preflight::check(adb, input, path, options, instruct, cancelled).await?;
    }
    Ok(())
}

fn can_resume_without_release(options: &Options) -> bool {
    options.command == "install"
        && options.install_path.is_none()
        && options.from_dir.is_none()
        && options.requested_version.is_none()
        && options.release_base == crate::cli::RELEASE_BASE
}

async fn prepared_input(
    options: &Options,
    scratch: &Scratch,
    cancelled: &crate::Cancellation,
    implicit: bool,
) -> Result<Option<Input>> {
    if options.config.as_ref().is_some_and(|path| !path.is_file()) {
        return Err(Failure("config_unreadable"));
    }
    match resolve_input(options, scratch, cancelled).await {
        Ok(input) if input.bundle().native && options.install_path == Some(InstallPath::Legacy) => {
            Err(Failure("native_release_requires_a2"))
        }
        Ok(input) => Ok(Some(input)),
        Err(Failure("download_failed")) if implicit => Ok(None),
        Err(error) => Err(error),
    }
}

/// Install keeps an installed config unless forced: refuse a different file
/// before any device effect instead of ignoring it. Reads compare as adb
/// returns them, with CRLF as LF. No readable config means a fresh device.
async fn kept_config(adb: &Adb, options: &Options) -> Result<()> {
    let Some(path) = options
        .config
        .as_ref()
        .filter(|_| options.command == "install" && !options.force)
    else {
        return Ok(());
    };
    let Ok((true, installed)) = adb.script("setup-config").await else {
        return Ok(());
    };
    let installed = Secret::new(installed);
    let given = fs::read(path).map_err(|_| Failure("config_unreadable"))?;
    let given = Secret::new(String::from_utf8_lossy(&given).replace("\r\n", "\n"));
    if given.expose() == installed.expose() {
        return Ok(());
    }
    Err(Failure("install_config_requires_force"))
}

async fn selected(options: &Options) -> Result<(Adb, InstallPath)> {
    let mut adb = Adb::discover(options.adb.as_deref())?;
    adb.select_ready(options.serial.as_deref()).await?;
    let owner = adb.installed_owner().await?;
    Ok((adb, owner))
}

async fn resolve_input(options: &Options, scratch: &Scratch, cancelled: &crate::Cancellation) -> Result<Input> {
    if let Some(directory) = &options.from_dir {
        return integrity::offline(directory, scratch.0.join("bundle")).map(Input::Offline);
    }
    let release = cancelled
        .until(crate::release::fetch(&options.release_base, options.version()))
        .await?;
    let bundle = integrity::snapshot_archive(&release, scratch.0.join("bundle"))?;
    Ok(Input::Remote(release, bundle))
}

#[cfg(test)]
#[path = "../tests/a2/staging.rs"]
mod staging_tests;

async fn legacy(
    adb: &Adb,
    scratch: &Scratch,
    input: &Input,
    options: &Options,
    key: Option<&Secret<String>>,
    (present, ask_wake, instruct): (
        impl FnMut(&crate::setup::Prompt) -> Result<()>,
        impl FnMut() -> Result<()>,
        impl FnMut(&str) -> Result<()>,
    ),
    cancelled: &crate::Cancellation,
) -> Result<String> {
    ready_to_install(adb, InstallPath::Legacy, Some(input), options, instruct, cancelled).await?;
    let adapter = scratch.0.join("adapter.sh");
    fs::write(&adapter, ADAPTER).map_err(|_| Failure("temporary_files_failed"))?;
    if options.reclaim_caches == ReclaimCaches::Skip {
        let (stopped, output) = adb.script("stop").await?;
        if !stopped || output != "echo-install: stopped\n" {
            return Err(Failure("stop_failed"));
        }
    }
    let name = scratch
        .0
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(Failure("temporary_files_failed"))?;
    let stage = format!("/data/local/tmp/{name}");
    adb.shell(&format!(
        "test ! -L /data/local/tmp && test -d /data/local/tmp && umask 077 && mkdir '{stage}'"
    ))
    .await?;
    let result = async {
        let version = stage_install(adb, scratch, &stage, &adapter, input, options).await?;
        let start = format!("sh '{stage}/bundle/scripts/echo-install.sh' --device start");
        let (connection, now) =
            installed_connection(adb, (&stage, key), (Some(start), &version), options, cancelled).await?;
        connection.guide_cancellable(now, present, ask_wake, cancelled).await?;
        Ok(version)
    }
    .await;
    clean_stage(adb, &stage).await.and(result)
}

async fn clean_stage(adb: &Adb, stage: &str) -> Result<()> {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        adb.shell(&format!("rm -rf '{stage}'")),
    )
    .await
    .map_err(|_| Failure("stage_cleanup_failed"))?
    .map(drop)
    .map_err(|_| Failure("stage_cleanup_failed"))
}

/// Select the installed connection for guided setup, delivering a given key
/// while stopped. The host's Unix time comes with it for the guide.
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
async fn installed_connection(
    adb: &Adb,
    (stage, key): (&str, Option<&Secret<String>>),
    (start, version): (Option<String>, &str),
    options: &Options,
    cancelled: &crate::Cancellation,
) -> Result<(crate::setup::InstalledConnection, u64)> {
    cancelled.until(async { Ok(()) }).await?;
    let deadline = tokio::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(options.timeout_seconds))
        .ok_or(Failure("setup_timeout"))?;
    let connection =
        crate::setup::InstalledConnection::selected(adb.clone(), deadline, start, Some(version.to_owned()))
            .await?
            .with_host_signin(options.sign_in == crate::cli::SignIn::Host);
    if let Some(key) = key {
        if adb.owner() == InstallPath::A2 {
            connection.stop().await?;
        }
        connection.install_api_key(stage, key).await?;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| Failure("setup_clock_invalid"))?
        .as_secs();
    Ok((connection, now))
}

/// Check local inputs before any download or device effect: an update keeps
/// the installed config unless forced, a forced config must be readable, and
/// a key needs a config that does not keep `ChatGPT` sign-in.
fn local_inputs(options: &Options) -> Result<Option<Secret<String>>> {
    if options.command == "update" && options.config.is_some() && !options.force {
        return Err(Failure("update_config_requires_force"));
    }
    if options.force
        && !options
            .config
            .as_ref()
            .is_some_and(|path| path.is_file() && fs::File::open(path).is_ok())
    {
        return Err(Failure("config_unreadable"));
    }
    let Some(path) = &options.openai_api_key_file else {
        return Ok(None);
    };
    let key = api_key::read(path)?;
    if let Some(config) = &options.config {
        let raw = fs::read_to_string(config).map_err(|_| Failure("config_unreadable"))?;
        if bridge_config::BridgeConfig::parse(&raw)?.live()?.0 != api_key::AuthMode::ApiKey {
            return Err(Failure("api_key_config_mode_chatgpt"));
        }
    }
    Ok(Some(key))
}

async fn stage_install(
    adb: &Adb,
    scratch: &Scratch,
    stage: &str,
    adapter: &std::path::Path,
    input: &Input,
    options: &Options,
) -> Result<String> {
    let version = stage_bundle(adb, scratch, stage, adapter, input).await?;
    let bundle = format!("{stage}/bundle");
    let mut command = format!(
        "sh '{bundle}/scripts/echo-install.sh' --device install --bundle '{bundle}' --release-version '{version}'"
    );
    if let Some(config) = &options.config {
        adb.push(config, &format!("{stage}/config")).await?;
        let _ = write!(command, " --config '{stage}/config'");
    }
    if options.force {
        command.push_str(" --force");
    }
    adb.shell(&command).await.map_err(|_| Failure("install_failed"))?;
    adb.shell(&format!("sh '{bundle}/scripts/echo-install.sh' --device screen-setup"))
        .await
        .map_err(|_| Failure("screen_setup_failed"))?;
    Ok(version)
}

async fn stage_bundle(
    adb: &Adb,
    scratch: &Scratch,
    stage: &str,
    adapter: &std::path::Path,
    input: &Input,
) -> Result<String> {
    adb.push(adapter, &format!("{stage}/adapter.sh")).await?;
    let bundle = format!("{stage}/bundle");
    let version = match input {
        Input::Remote(release, _) => {
            let archive = scratch.0.join("archive.tar.gz");
            fs::write(&archive, &release.bytes).map_err(|_| Failure("temporary_files_failed"))?;
            adb.push(&archive, &format!("{stage}/archive.tar.gz")).await?;
            adb.shell(&format!("sh '{stage}/adapter.sh' --device prepare-archive --archive '{stage}/archive.tar.gz' --sha256 '{}' --stage '{stage}'", release.digest)).await
                .map_err(|_| Failure("unsafe_archive_or_missing_device_tools"))?;
            release.version.clone()
        }
        Input::Offline(input) => {
            // The destination is new under the private stage. Transfer the verified
            // snapshot recursively in one sync session, including the attribution tree.
            adb.push(&input.root, &bundle).await?;
            input.version.clone()
        }
    };
    Ok(version)
}
