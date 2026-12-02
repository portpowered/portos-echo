//! Transfer native inputs by adb sync. Only verification records use host stdin.
use crate::{
    Failure, Result,
    adb::Adb,
    integrity::{MANIFEST_LIMIT, hex_digest},
};
use echo_contracts::secret::Secret;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufRead as _, BufReader, Read as _, Write as _},
    path::Path,
};

const STAGE_FAILED: Failure = Failure("a2_stage_failed");
const PRIVATE_LIMIT: u64 = 1024 * 1024;
const STAGED: &str = "printf 'release staged\\n'";

// Check the ancestry before opening any leaf. The stage and its subdirectories
// are private to root, so an unprivileged process cannot replace a checked file.
const VERIFY: &str = r#"set -e;
test ! -L /data/local;
case "$(stat -c %u:%g:%a /data/local)" in 0:0:751|0:0:755) ;; *) exit 1;; esac;
stage_dir() {
    test ! -L "$1" && test -d "$1" && test "$(stat -c %u:%g:%a "$1")" = 0:0:700 || exit 1;
};
stage_file() {
    test ! -L "$1" && test -f "$1" && test "$(stat -c %u:%g:%h "$1")" = 0:0:1 || exit 1;
    chmod "$2" "$1";
    read -r size hash;
    if test "$(stat -c %s "$1")" != "$size"; then
        printf '%s\n' 'echo-bridge install: truncated staged release input' >&2; exit 1;
    fi;
    sum=$(sha256sum < "$1");
    if test "${sum%% *}" != "$hash"; then
        printf '%s\n' 'echo-bridge install: install manifest checksum mismatch' >&2; exit 1;
    fi;
};"#;

pub(super) async fn native(
    adb: &Adb,
    bundle: &Path,
    scratch: &Path,
    stage: &str,
    policy: Option<&[u8]>,
    config: Option<&Path>,
) -> Result<()> {
    let destination = format!("{stage}/bundle");
    let candidate = format!("{destination}/bin/echo-bridge");
    let frame = format!("{stage}/.release-input");
    let local_frame = scratch.join(".release-input");
    let local_candidate = bundle.join("bin/echo-bridge");
    pack(&local_frame, bundle, policy.unwrap_or_default())?;
    let records = format!(
        "{}{}",
        record(File::open(&local_candidate).map_err(|_| STAGE_FAILED)?, u64::MAX)?,
        record(File::open(&local_frame).map_err(|_| STAGE_FAILED)?, u64::MAX)?
    );

    adb.shell(&format!("umask 077; mkdir -p '{destination}/bin'")).await?;
    adb.push(&local_candidate, &candidate).await?;
    adb.push(&local_frame, &frame).await?;
    adb.stage_input(
        &format!(
            "{VERIFY} stage_dir '{stage}'; stage_dir '{destination}'; stage_dir '{destination}/bin'; \
             stage_file '{candidate}' 755; stage_file '{frame}' 600; \
             '{candidate}' install --receive-stage '{destination}' < '{frame}'; rm '{frame}'"
        ),
        records.as_bytes(),
    )
    .await?;
    if let Some(config) = config {
        let path = format!("{destination}/.host-config");
        let dirs = format!("stage_dir '{stage}'; stage_dir '{destination}';");
        let file = File::open(config).map_err(|_| STAGE_FAILED)?;
        send_config(adb, config, file, &path, &dirs, STAGED).await?;
    }
    Ok(())
}

pub(super) async fn configure(adb: &Adb, config: &Path, file: File, stage: &str) -> Result<()> {
    let path = format!("{stage}/.host-config");
    let owner = crate::adb::a2_command("config-write");
    let apply = format!("( {owner} ) < '{path}'; {STAGED}");
    send_config(adb, config, file, &path, &format!("stage_dir '{stage}';"), &apply)
        .await
        .map_err(|_| Failure("setup_config_invalid"))
}

async fn send_config(adb: &Adb, source: &Path, file: File, path: &str, dirs: &str, apply: &str) -> Result<()> {
    // The digest is also private. Keep it off argv and out of diagnostics.
    let record = Secret::new(record(file, PRIVATE_LIMIT)?);
    adb.push(source, path).await?;
    adb.stage_input(
        &format!("{VERIFY} {dirs} stage_file '{path}' 600; {apply}"),
        record.expose().as_bytes(),
    )
    .await
}

fn record(file: File, limit: u64) -> Result<String> {
    let size = file.metadata().map_err(|_| STAGE_FAILED)?.len();
    if size == 0 || size > limit {
        return Err(STAGE_FAILED);
    }
    let mut hash = Sha256::new();
    let mut reader = BufReader::new(file.take(size.saturating_add(1)));
    let mut read = 0;
    loop {
        let bytes = reader.fill_buf().map_err(|_| STAGE_FAILED)?;
        let count = bytes.len();
        if count == 0 {
            break;
        }
        hash.update(bytes);
        reader.consume(count);
        read += count as u64;
    }
    if read != size {
        return Err(STAGE_FAILED);
    }
    Ok(format!("{size} {}\n", hex_digest(&hash.finalize())))
}

fn pack(path: &Path, bundle: &Path, policy: &[u8]) -> Result<()> {
    let mut frame = File::create_new(path).map_err(|_| STAGE_FAILED)?;
    for (name, limit) in [
        ("MANIFEST", MANIFEST_LIMIT),
        ("bin/codex-app-server", 384 * 1024 * 1024),
        ("bin/cacert.pem", PRIVATE_LIMIT),
        ("examples/bridge.echo.toml", PRIVATE_LIMIT),
    ] {
        append_file(&mut frame, &bundle.join(name), limit)?;
    }
    if policy.len() as u64 > PRIVATE_LIMIT {
        return Err(STAGE_FAILED);
    }
    frame
        .write_all(&(policy.len() as u64).to_le_bytes())
        .map_err(|_| STAGE_FAILED)?;
    frame.write_all(policy).map_err(|_| STAGE_FAILED)?;
    // Retain the optional config slot for existing candidates. Config stays
    // in its original host file and takes its own verified sync transfer.
    frame.write_all(&0_u64.to_le_bytes()).map_err(|_| STAGE_FAILED)
}

fn append_file(frame: &mut File, path: &Path, limit: u64) -> Result<()> {
    let file = File::open(path).map_err(|_| STAGE_FAILED)?;
    let size = file.metadata().map_err(|_| STAGE_FAILED)?.len();
    if size == 0 || size > limit {
        return Err(STAGE_FAILED);
    }
    frame.write_all(&size.to_le_bytes()).map_err(|_| STAGE_FAILED)?;
    if io::copy(&mut file.take(size + 1), frame).map_err(|_| STAGE_FAILED)? != size {
        return Err(STAGE_FAILED);
    }
    Ok(())
}
