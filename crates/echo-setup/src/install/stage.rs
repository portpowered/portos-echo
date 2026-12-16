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
/// Android 7.1 has no `sha256sum`; the reply says so there and is empty elsewhere.
const PROBE: &str = "command -v sha256sum >/dev/null || echo no-sha256sum";

// Check the ancestry before opening any leaf. The stage and its subdirectories
// are private to root, so an unprivileged process cannot replace a checked file.
const VERIFY: &str = r#"set -e;
test ! -L /data/local;
case "$(stat -c %u:%g:%a /data/local)" in 0:0:751|0:0:755) ;; *) exit 1;; esac;
stage_dir() {
    test ! -L "$1" && test -d "$1" && test "$(stat -c %u:%a "$1")" = 0:700 || exit 1;
};
stage_file() {
    test ! -L "$1" && test -f "$1" && test "$(stat -c %u:%h "$1")" = 0:1 || exit 1;
    read -r size hash;
    if test "$(stat -c %s "$1")" != "$size"; then
        printf '%s\n' 'echo-bridge install: truncated staged release input' >&2; exit 1;
    fi;
    sum=$(sha256sum < "$1");
    if test "${sum%% *}" != "$hash"; then
        printf '%s\n' 'echo-bridge install: install manifest checksum mismatch' >&2; exit 1;
    fi;
    chmod "$2" "$1";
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
    let candidate_record = record(File::open(&local_candidate).map_err(|_| STAGE_FAILED)?, u64::MAX)?;
    let records = format!(
        "{candidate_record}{}",
        record(File::open(&local_frame).map_err(|_| STAGE_FAILED)?, u64::MAX)?
    );

    let tools = adb
        .shell(&format!("umask 077; mkdir -p '{destination}/bin' && {{ {PROBE}; }}"))
        .await?;
    adb.push(&local_candidate, &candidate).await?;
    adb.push(&local_frame, &frame).await?;
    let hasher = match tools.as_str() {
        "" => String::new(),
        "no-sha256sum\n" => {
            pulled(adb, &candidate, &scratch.join(".candidate-check"), &candidate_record).await?;
            candidate_sha256(&candidate)
        }
        _ => return Err(STAGE_FAILED),
    };
    adb.stage_input(&receive(&hasher, stage), records.as_bytes()).await?;
    if let Some(config) = config {
        let path = format!("{destination}/.host-config");
        let dirs = format!("{hasher}stage_dir '{stage}'; stage_dir '{destination}';");
        let file = File::open(config).map_err(|_| STAGE_FAILED)?;
        send_config(adb, config, file, &path, &dirs, STAGED).await?;
    }
    Ok(())
}

/// Verify both staged inputs, then let the candidate receive its frame.
fn receive(hasher: &str, stage: &str) -> String {
    let destination = format!("{stage}/bundle");
    let candidate = format!("{destination}/bin/echo-bridge");
    let frame = format!("{stage}/.release-input");
    format!(
        "{VERIFY} {hasher}stage_dir '{stage}'; stage_dir '{destination}'; stage_dir '{destination}/bin'; \
         stage_file '{candidate}' 755; stage_file '{frame}' 600; \
         '{candidate}' install --receive-stage '{destination}' < '{frame}'; rm '{frame}'"
    )
}

/// Without `sha256sum` the staged binary hashes, so it is trusted only after
/// the host reads it back from the root-only stage and checks that copy.
async fn pulled(adb: &Adb, remote: &str, local: &Path, expected: &str) -> Result<()> {
    adb.pull(remote, local).await.map_err(|_| STAGE_FAILED)?;
    let read = File::open(local)
        .map_err(|_| STAGE_FAILED)
        .and_then(|file| record(file, u64::MAX));
    let _ = std::fs::remove_file(local);
    if read? == expected { Ok(()) } else { Err(STAGE_FAILED) }
}

/// The host-checked candidate stands in for `sha256sum`. `stage_file` calls it
/// only after its own checks, first on the candidate itself.
fn candidate_sha256(candidate: &str) -> String {
    format!("sha256sum() {{ chmod 755 '{candidate}' && '{candidate}' install --sha256; }}; ")
}

pub(super) async fn configure(adb: &Adb, config: &Path, file: File, stage: &str) -> Result<()> {
    let path = format!("{stage}/.host-config");
    let owner = crate::adb::a2_command("config-write");
    let apply = format!("( {owner} ) < '{path}'; {STAGED}");
    let dirs = format!("{}stage_dir '{stage}';", crate::adb::a2_sha256());
    send_config(adb, config, file, &path, &dirs, &apply)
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{
        fs,
        io::Write as _,
        os::unix::fs::{DirBuilderExt as _, PermissionsExt as _, symlink},
        path::Path,
        process::{Command, Output, Stdio},
    };

    type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

    /// Map only ownership to root, as the device sees the stage; modes, link
    /// counts and sizes stay real.
    const STAT: &str = r#"stat() { case "$2" in
        %u:%g:*) format=$2; shift 2; command stat -c "0:0:${format#%u:%g:}" "$@";;
        %u:*) format=$2; shift 2; command stat -c "0:${format#%u:}" "$@";;
        *) command stat "$@";; esac; }; "#;
    /// The staged binary: the host's sha256sum stands in for `install
    /// --sha256`, which echo-bridge-install tests. Every call is recorded.
    const CANDIDATE: &str = "#!/bin/sh\nprintf '%s\\n' \"$1 $2\" >> \"${0%/bundle/bin/echo-bridge}/calls\"\n\
        case $2 in --sha256) exec /usr/bin/sha256sum ;; --receive-stage) cat >/dev/null; echo 'release staged' ;; esac\n";

    /// Stage a candidate and frame under `root` and run the receive command on
    /// a PATH with `sha256sum` only when `athena`.
    fn staged(root: &Path, hasher: &str, athena: bool, frame: &[u8]) -> Outcome<Output> {
        let _ = fs::remove_dir_all(root);
        let local = root.join("data/local");
        fs::create_dir_all(&local)?;
        fs::set_permissions(&local, fs::Permissions::from_mode(0o755))?;
        let stage = local.join("echo-setup-test");
        let mut private = fs::DirBuilder::new();
        private.mode(0o700);
        for dir in ["", "/bundle", "/bundle/bin"] {
            private.create(format!("{}{dir}", stage.display()))?;
        }
        fs::write(stage.join("bundle/bin/echo-bridge"), CANDIDATE)?;
        fs::write(stage.join(".release-input"), b"frame")?;
        let record = |name: &str| -> Outcome<String> {
            let file = fs::File::open(stage.join(name))?;
            super::record(file, u64::MAX).map_err(|failure| failure.0.into())
        };
        let records = format!("{}{}", record("bundle/bin/echo-bridge")?, record(".release-input")?);
        fs::write(stage.join(".release-input"), frame)?;
        let tools = root.join("tools");
        fs::create_dir(&tools)?;
        let names: &[&str] = if athena {
            &["stat", "chmod", "rm", "cat", "sha256sum"]
        } else {
            &["stat", "chmod", "rm", "cat"]
        };
        for tool in names {
            symlink(Path::new("/usr/bin").join(tool), tools.join(tool))?;
        }
        let root = root.to_str().ok_or("fixture path")?;
        let local = format!("{root}/data/local");
        let command = super::receive(hasher, "/data/local/echo-setup-test").replace("/data/local", &local);
        let mut child = Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("{STAT}{command}"))
            .env("PATH", tools)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().ok_or("stdin")?.write_all(records.as_bytes())?;
        Ok(child.wait_with_output()?)
    }

    fn staged_ok(output: &Output) -> (Option<i32>, &str, &str) {
        fn text(bytes: &[u8]) -> &str {
            std::str::from_utf8(bytes).unwrap_or("<binary>")
        }
        (output.status.code(), text(&output.stdout), text(&output.stderr))
    }

    fn calls(root: &Path) -> String {
        fs::read_to_string(root.join("data/local/echo-setup-test/calls")).unwrap_or_default()
    }

    #[test]
    fn staging_verifies_with_the_host_checked_candidate_without_sha256sum() -> Outcome<()> {
        let root = std::env::temp_dir().join(format!("echo-setup-stage-cronos-{}", std::process::id()));
        let hasher = super::candidate_sha256("/data/local/echo-setup-test/bundle/bin/echo-bridge");
        let output = staged(&root, &hasher, false, b"frame")?;
        assert_eq!(staged_ok(&output), (Some(0), "release staged\n", ""));
        // The candidate hashes itself, then the frame, then receives.
        assert_eq!(
            calls(&root),
            "install --sha256\ninstall --sha256\ninstall --receive-stage\n"
        );
        let mode = fs::metadata(root.join("data/local/echo-setup-test/bundle/bin/echo-bridge"))?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);

        let output = staged(&root, &hasher, false, b"framf")?;
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            b"echo-bridge install: install manifest checksum mismatch\n"
        );
        assert_eq!(calls(&root), "install --sha256\ninstall --sha256\n");
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    #[test]
    fn staging_keeps_sha256sum_where_the_device_has_it() -> Outcome<()> {
        let root = std::env::temp_dir().join(format!("echo-setup-stage-athena-{}", std::process::id()));
        let output = staged(&root, "", true, b"frame")?;
        assert_eq!(staged_ok(&output), (Some(0), "release staged\n", ""));
        assert_eq!(calls(&root), "install --receive-stage\n");
        // The device has no sha256sum and nothing stands in: staging stops.
        assert!(!staged(&root, "", false, b"frame")?.status.success());
        assert_eq!(calls(&root), "");
        fs::remove_dir_all(&root)?;
        Ok(())
    }

    /// The host half against the recording fake adb. `flags` mark a device
    /// without sha256sum (`no-sha256sum`) or a read-back that differs.
    async fn host_staging(name: &str, flags: &[&str]) -> Outcome<(crate::Result<()>, Vec<Vec<String>>)> {
        let root = std::env::temp_dir().join(format!("echo-setup-host-stage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let adb = root.join("adb");
        let fake = std::env::current_exe()?
            .ancestors()
            .map(|parent| parent.join("echo-setup-test-adb"))
            .find(|path| path.is_file())
            .ok_or("Cargo-built fake adb missing")?;
        for (member, bytes) in [
            ("bundle/bin/echo-bridge", &b"candidate"[..]),
            ("bundle/bin/cacert.pem", b"ca"),
            ("bundle/MANIFEST", b"{}"),
            ("bundle/examples/bridge.echo.toml", b"# example"),
        ] {
            fs::create_dir_all(root.join(member).parent().ok_or("fixture parent")?)?;
            fs::write(root.join(member), bytes)?;
        }
        fs::create_dir(root.join("scratch"))?;
        for flag in flags {
            fs::write(root.join(flag), b"")?;
        }
        symlink(fake, &adb)?;
        let adb = crate::adb::Adb::discover(Some(&adb)).map_err(|failure| failure.0)?;
        let result = super::native(&adb, &root.join("bundle"), &root.join("scratch"), STAGE, None, None).await;
        assert!(!root.join("scratch/.candidate-check").exists());
        let ledger = fs::read_to_string(root.join("ledger"))?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        fs::remove_dir_all(&root)?;
        Ok((result, ledger))
    }

    const STAGE: &str = "/data/local/echo-setup-test";
    const CANDIDATE_PATH: &str = "/data/local/echo-setup-test/bundle/bin/echo-bridge";

    #[tokio::test]
    async fn staging_reads_the_candidate_back_only_without_sha256sum() -> Outcome<()> {
        let (result, ledger) = host_staging("athena", &[]).await?;
        assert_eq!(result, Ok(()));
        assert!(!ledger.iter().any(|call| call[0] == "pull"));
        assert_eq!(
            ledger.last().ok_or("ledger")?,
            &["shell", "-T", &super::receive("", STAGE)]
        );

        let (result, ledger) = host_staging("cronos", &["no-sha256sum"]).await?;
        assert_eq!(result, Ok(()));
        let steps: Vec<_> = ledger
            .iter()
            .map(|call| match (call[0].as_str(), call[1].as_str()) {
                ("pull", remote) => format!("pull {remote}"),
                ("shell", "-T") => "stage".to_owned(),
                (verb, _) => verb.to_owned(),
            })
            .collect();
        let pull = format!("pull {CANDIDATE_PATH}");
        assert_eq!(steps, ["shell", "push", "push", pull.as_str(), "stage"]);
        let hasher = super::candidate_sha256(CANDIDATE_PATH);
        assert_eq!(
            ledger.last().ok_or("ledger")?,
            &["shell", "-T", &super::receive(&hasher, STAGE)]
        );

        let (result, ledger) = host_staging("damaged", &["no-sha256sum", "pull-damaged"]).await?;
        assert_eq!(result, Err(crate::Failure("a2_stage_failed")));
        assert!(!ledger.iter().any(|call| call[0] == "shell" && call[1] == "-T"));
        Ok(())
    }
}
