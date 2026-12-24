//! A2 update: the staged candidate installs itself.
use super::super::{
    Scratch, clean_stage,
    disk_preflight::{MARGIN, free, staged_bytes},
    installed_connection,
};
use super::{
    PROTECTED_LOCAL, configure_private, create_stage, deadline, installer_failure, require_root, resume_supervisor,
    resumed,
};
use crate::{
    Cancellation, Failure, Result,
    adb::Adb,
    cli::{InstallPath, Options},
    integrity::OfflineBundle,
    setup::Prompt,
};
use echo_contracts::secret::Secret;

pub(in crate::install) async fn update(
    adb: &Adb,
    scratch: &Scratch,
    bundle: &OfflineBundle,
    options: &Options,
    key: Option<&Secret<String>>,
    (present, ask_wake, mut instruct): (
        impl FnMut(&Prompt) -> Result<()>,
        impl FnMut() -> Result<()>,
        impl FnMut(&str) -> Result<()>,
    ),
    cancelled: &Cancellation,
) -> Result<String> {
    cancelled.until(async { Ok(()) }).await?;
    if adb.owner() != InstallPath::A2 {
        return Err(Failure("native_update_requires_owner"));
    }
    require_root(adb).await?;
    let deadline = deadline(options)?;
    // A forced config replaces the installed one, and its mode was checked
    // locally; otherwise the key goes to the installed config.
    if key.is_some() && !options.force {
        let connection = crate::setup::InstalledConnection::selected(adb.clone(), deadline, None, None).await?;
        if connection.auth_mode() != super::super::api_key::AuthMode::ApiKey {
            return Err(Failure("api_key_mode_required"));
        }
    }
    if free(adb, options, cancelled).await? < update_bytes(bundle)? {
        return Err(Failure("insufficient_device_space"));
    }
    let stage = create_stage(adb, scratch).await?;
    let operation = apply_update(adb, bundle, scratch, &stage).await;
    clean_stage(adb, &stage).await.and(operation)?;
    // From here the update is committed; a cancellation leaves it running.
    let setup = async {
        if options.force || key.is_some() {
            configure_private(adb, scratch, options, key, deadline).await?;
        }
        resume_supervisor(adb).await?;
        // A bridge waiting for ChatGPT sign-in is healthy to the boot supervisor,
        // so the slot stabilizes and the sign-in is guided here, as install does.
        let running = crate::lifecycle::ProcessCheck::Running;
        super::local_time(adb, &bundle.version, deadline, running, &mut instruct).await?;
        super::super::packs::seed(adb, Some(bundle), deadline, cancelled).await?;
        let installed = installed_connection(adb, ("", None), (None, &bundle.version), options, cancelled);
        let (connection, now) = installed.await?;
        instruct(connection.sign_in_step(true))?;
        connection.guide_cancellable(now, present, ask_wake, cancelled).await
    }
    .await;
    resumed(adb, setup).await?;
    Ok(bundle.version.clone())
}

/// The free `/data` an update needs. The candidate moves its staged bridge
/// into the slots by rename and swaps slots with `RENAME_EXCHANGE`, so the
/// peak is the host stage (bridge, CA, manifest, example config) plus the
/// shared margin, which covers the digest files, receipt and private config.
/// The release that leaves the slots is freed only after the receipt commits.
fn update_bytes(bundle: &OfflineBundle) -> Result<u64> {
    staged_bytes(bundle)?
        .checked_add(MARGIN)
        .ok_or(Failure("device_space_unverified"))
}

async fn apply_update(adb: &Adb, bundle: &OfflineBundle, scratch: &Scratch, stage: &str) -> Result<()> {
    let staged = format!("{stage}/bundle");
    if bundle.native {
        super::super::stage::native(adb, &bundle.root, &scratch.0, stage, None, None).await?;
    } else {
        adb.push(&bundle.root, &staged).await?;
        adb.shell(&format!("chmod 755 '{staged}/bin/echo-bridge'")).await?;
    }
    // The staged release installs itself, as receive-stage and repair already
    // run it as root. An installed installer older than the bridge-only release
    // (#461) requires `bin/codex-app-server` in every stage and copies whole
    // slots; the candidate's own installer moves the stage into place and
    // swaps slots without copying. Rollback and uninstall still go through
    // the installed `bin/boot`.
    let (success, output, diagnostic) = adb
        .shell_diagnosed(&update_command(stage, &staged))
        .await
        .map_err(|_| Failure("a2_update_failed"))?;
    if success
        && (output == format!("parked {}\n", bundle.version) || output == format!("unchanged {}\n", bundle.version))
    {
        return Ok(());
    }
    Err(installer_failure([&output, &diagnostic], Failure("a2_update_failed")))
}

/// Runs the staged candidate's installer on its own private stage. The stage
/// is the root-only directory setup created under the protected `/data/local`;
/// the candidate must be a regular file with a single link.
fn update_command(stage: &str, staged: &str) -> String {
    let candidate = format!("{staged}/bin/echo-bridge");
    format!(
        "set -e; test ! -L '{stage}' && test -d '{stage}' \
        && test \"$(stat -c %u:%a '{stage}')\" = 0:700 || exit 1; {PROTECTED_LOCAL}; \
        test ! -L '{candidate}' && test -f '{candidate}' && test \"$(stat -c %h '{candidate}')\" = 1 || exit 1; \
        exec '{candidate}' install --host update '{staged}'"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a2_update_needs_one_staged_release_and_the_margin() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let scratch = Scratch::create().map_err(|_| "update preflight scratch")?;
        let root = scratch.0.join("bundle");
        for (name, size) in [
            ("MANIFEST", 1),
            ("bin/echo-bridge", 1000),
            ("bin/cacert.pem", 10),
            ("examples/bridge.echo.toml", 100),
            ("bin/codex-app-server", 5000),
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().ok_or("missing member parent")?)?;
            fs::write(path, vec![0; size])?;
        }
        let mut bundle = OfflineBundle {
            root,
            native: true,
            version: "0.2.0".into(),
        };
        assert_eq!(update_bytes(&bundle), Ok(1111 + MARGIN));
        bundle.native = false;
        assert_eq!(update_bytes(&bundle), Ok(6111 + MARGIN));
        Ok(())
    }

    #[test]
    fn a2_installer_diagnostics_map_to_fixed_categories() {
        let fallback = Failure("a2_update_failed");
        let signer = "echo-bridge install: applied Policy\necho-bridge install: incompatible screen APK signer\r\n";
        assert_eq!(
            installer_failure(["", signer], fallback),
            Failure("a2_screen_signer_incompatible")
        );
        let reboot = "echo-bridge install: reboot into the restored install before finishing\n";
        assert_eq!(
            installer_failure([reboot, ""], fallback),
            Failure("a2_retirement_reboot_pending")
        );
        assert_eq!(
            installer_failure(["", "echo-bridge install: open install file\n"], fallback),
            fallback
        );
        for (diagnostic, category) in [
            ("no stable A2 release to retain", "a2_update_no_stable_release"),
            (
                "requested version is not the stable installed release",
                "a2_update_version_not_stable",
            ),
            (
                "different release has an identical executable",
                "a2_update_identical_executable",
            ),
        ] {
            let stderr = format!("echo-bridge install: {diagnostic}\n");
            assert_eq!(installer_failure(["", &stderr], fallback), Failure(category));
            let fix = crate::cli::output::error_line(category);
            assert!(fix.contains(". Nothing changed. "), "{fix}");
        }
    }

    #[test]
    fn a2_update_runs_the_staged_candidate_on_its_private_stage() {
        let command = update_command("/data/local/echo-setup-1", "/data/local/echo-setup-1/bundle");
        assert!(
            command.starts_with("set -e; test ! -L '/data/local/echo-setup-1' && test -d '/data/local/echo-setup-1'")
        );
        assert!(command.contains("|| exit 1; test ! -L /data/local;"));
        assert!(command.contains("test \"$(stat -c %h '/data/local/echo-setup-1/bundle/bin/echo-bridge')\" = 1"));
        assert!(command.ends_with(
            "exec '/data/local/echo-setup-1/bundle/bin/echo-bridge' install --host update '/data/local/echo-setup-1/bundle'"
        ));
        assert!(!command.contains("bin/boot"));
    }
}
