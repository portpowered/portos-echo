//! C1 stages the executable through adb sync, with fixed auxiliary files on stdin.
use crate::{
    Failure, Result,
    adb::Adb,
    integrity::{MANIFEST_LIMIT, OfflineBundle},
};
use std::{fs::File, io::Read, path::Path};

pub(super) async fn native(
    adb: &Adb,
    bundle: &OfflineBundle,
    stage: &str,
    policy: Option<&[u8]>,
    config: Option<&Path>,
) -> Result<()> {
    let destination = format!("{stage}/bundle");
    let candidate = format!("{destination}/bin/echo-bridge");
    let input = payload(bundle, policy, config)?;
    adb.shell(&format!("umask 077; mkdir -p '{destination}/bin'")).await?;
    adb.push(&bundle.root.join("bin/echo-bridge"), &candidate).await?;
    adb.shell(&format!("chmod 755 '{candidate}'")).await?;
    adb.stage_input(
        &format!("'{candidate}' install --receive-stage '{destination}'"),
        input.expose(),
    )
    .await
}

fn payload(
    bundle: &OfflineBundle,
    policy: Option<&[u8]>,
    config: Option<&Path>,
) -> Result<echo_contracts::secret::Secret<Vec<u8>>> {
    let mut input = Vec::new();
    for (name, limit) in [
        ("MANIFEST", MANIFEST_LIMIT),
        ("bin/codex-app-server", 384 * 1024 * 1024),
        ("bin/cacert.pem", 1024 * 1024),
        ("examples/bridge.echo.toml", 1024 * 1024),
    ] {
        append_file(&mut input, &bundle.root.join(name), limit)?;
    }
    let policy = policy.unwrap_or_default();
    if policy.len() > 1024 * 1024 {
        return Err(Failure("a2_stage_failed"));
    }
    append_size(&mut input, policy.len() as u64);
    input.extend_from_slice(policy);
    if let Some(config) = config {
        append_file(&mut input, config, 1024 * 1024)?;
    } else {
        append_size(&mut input, 0);
    }
    Ok(echo_contracts::secret::Secret::new(input))
}

fn append_file(input: &mut Vec<u8>, path: &Path, limit: u64) -> Result<()> {
    let error = Failure("a2_stage_failed");
    let file = File::open(path).map_err(|_| error)?;
    let size = file.metadata().map_err(|_| error)?.len();
    if size == 0 || size > limit {
        return Err(error);
    }
    append_size(input, size);
    if file.take(limit + 1).read_to_end(input).map_err(|_| error)? as u64 != size {
        return Err(error);
    }
    Ok(())
}

fn append_size(input: &mut Vec<u8>, size: u64) {
    input.extend_from_slice(&size.to_le_bytes());
}
