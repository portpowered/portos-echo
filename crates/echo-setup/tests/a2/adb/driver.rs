//! Fake transport for the Linux transaction witness. Paths resolve into a
//! per-test fixture. The real installer test process decides mutation results.

use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const INSTALL: &str = "data/local/echo/bin/.install";

pub(crate) fn adapter(root: &Path, command: &str) -> io::Result<()> {
    let operation = command
        .rsplit(' ')
        .next()
        .ok_or_else(|| io::Error::other("missing operation"))?;
    let mut source = String::new();
    io::stdin().read_to_string(&mut source)?;
    if operation == "reclaim-caches" {
        let local = root.join("data/local");
        let local = local.to_str().ok_or_else(|| io::Error::other("invalid fixture path"))?;
        source = source.replace("/data/local", local);
    }
    let mut path = root.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    let mut child = Command::new("sh")
        .args(["-s", "--", "--device", operation])
        .env("PATH", path)
        .env("TMPDIR", root)
        .env("ECHO_SETUP_TEST_ROOT", root)
        .env("ECHO_SETUP_TEST_FREE_KIB", fs::read_to_string(root.join("free-kib"))?)
        .stdin(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing adapter stdin"))?
        .write_all(source.as_bytes())?;
    if !child.wait()?.success() {
        std::process::exit(1);
    }
    if operation == "reclaim-caches" && root.join("after-free-kib").exists() {
        fs::copy(root.join("after-free-kib"), root.join("free-kib"))?;
    }
    Ok(())
}

pub(crate) fn capacity(root: &Path, command: &str) -> io::Result<()> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/echo-install-setup.sh");
    let mut path = root.as_os_str().to_owned();
    path.push(":/usr/bin:/bin");
    let output = Command::new("sh")
        .env("PATH", path)
        .env("ECHO_SETUP_TEST_FREE_KIB", fs::read_to_string(root.join("free-kib"))?)
        .args(["-ec", ". \"$1\"; setup_install_capacity \"$2\" \"$3\"", "sh"])
        .arg(script)
        .arg(root.join("data/local"))
        .arg(command.rsplit(' ').next().unwrap_or_default())
        .output()?;
    if output.status.success() {
        io::stdout().write_all(&output.stdout)
    } else {
        Err(io::Error::other("fixture capacity probe failed"))
    }
}

pub(crate) fn find(root: &Path) -> Option<PathBuf> {
    std::env::var_os("ECHO_SETUP_TEST_A2_DRIVER")
        .map(PathBuf::from)
        .or_else(|| fs::read_to_string(root.join("native-driver")).ok().map(PathBuf::from))
}

fn transport(root: &Path, harness: &Path, operation: &str) -> io::Result<()> {
    transact(root, harness, operation, None)
}

fn transact(root: &Path, harness: &Path, operation: &str, input: Option<&[u8]>) -> io::Result<()> {
    let mut child = Command::new(harness)
        .args([
            "--exact",
            "install::tests::lifecycle::native::transaction_child",
            "--nocapture",
        ])
        .env("ECHO_SETUP_TEST_A2_OP", operation)
        .env("ECHO_SETUP_TEST_ROOT", root)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing fixture stdin"))?
            .write_all(input)?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&output.stdout).into_owned()));
    }
    let stdout = String::from_utf8(output.stdout).map_err(io::Error::other)?;
    let response = stdout
        .lines()
        .find_map(|line| line.strip_prefix("TRANSACTION="))
        .ok_or_else(|| io::Error::other("missing transaction response"))?;
    let response: Result<String, String> = serde_json::from_str(response)?;
    match response {
        Ok(value) if value.is_empty() => Ok(()),
        Ok(value) => {
            if operation.starts_with("update ") {
                fs::write(root.join("update-response"), &value)?;
            }
            writeln!(io::stdout(), "{value}")
        }
        Err(error) => {
            fs::write(root.join("transaction-error"), error)?;
            std::process::exit(1);
        }
    }
}

pub(crate) fn stage_input(root: &Path, harness: &Path, command: &str, input: &[u8]) -> io::Result<()> {
    if command.contains(" stage_file '") {
        return verified_input(root, harness, command, input);
    }
    let path = quoted(root, command)?;
    let relative = path.strip_prefix(root).map_err(io::Error::other)?;
    fs::write(root.join("raw-frame-length"), input.len().to_string())?;
    transact(root, harness, &format!("receive /{}", relative.display()), Some(input))
}

fn verified_input(root: &Path, harness: &Path, command: &str, input: &[u8]) -> io::Result<()> {
    let command = command.replace("/data/local", "data/local");
    let (operation, command) = if let Some((head, tail)) = command.split_once(" install --receive-stage ") {
        let (verify, _) = head
            .rsplit_once("; ")
            .ok_or_else(|| io::Error::other("missing verifier"))?;
        ("receive", format!("{verify}; \"$FIXTURE_ADB\" {tail}"))
    } else if command.contains("--host config-write") {
        (
            "config-write",
            command.replace(
                "exec data/local/echo/bin/boot install --host config-write",
                "exec \"$FIXTURE_ADB\"",
            ),
        )
    } else {
        ("verify", command)
    };
    let input = verification_records(root, &command, operation, input)?;
    // Only the filesystem root, test ownership and device process entry points
    // are mapped. Run the same shell guards, size and SHA checks, and redirection.
    let stat = r#"stat() { case "$2" in
        %u:%g:*) format=$2; shift 2; command stat -c "0:0:${format#%u:%g:}" "$@";;
        %u:*) format=$2; shift 2; command stat -c "0:${format#%u:}" "$@";;
        *) command stat "$@";; esac; };"#;
    let mut child = Command::new("sh")
        .args(["-c", &format!("{stat} {command}")])
        .current_dir(root)
        .env("FIXTURE_ADB", std::env::current_exe()?)
        .env("ECHO_SETUP_TEST_STAGE_CHILD", operation)
        .env("ECHO_SETUP_TEST_A2_DRIVER", harness)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing verify stdin"))?
        .write_all(&input)?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        if !output.stderr.is_empty() {
            fs::write(root.join("verification-error"), output.stderr)?;
        }
        std::process::exit(1);
    }
    Ok(())
}

fn verification_records(root: &Path, command: &str, operation: &str, input: &[u8]) -> io::Result<Vec<u8>> {
    let records: Vec<_> = input.split_inclusive(|byte| *byte == b'\n').collect();
    assert_eq!(records.len(), if operation == "receive" { 2 } else { 1 });
    for record in &records {
        let record = std::str::from_utf8(record).map_err(io::Error::other)?;
        let (size, hash) = record
            .strip_suffix('\n')
            .and_then(|line| line.split_once(' '))
            .ok_or_else(|| io::Error::other("invalid size/hash record"))?;
        assert_eq!(size.parse::<u64>().map_err(io::Error::other)?.to_string(), size);
        assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }
    if operation == "receive" && root.join("manifest-digest").exists() {
        let frame = quoted(root, &command.replace("data/local", "/data/local"))?;
        let bytes = fs::read(frame)?;
        let mut input = records[0].to_vec();
        writeln!(input, "{} {}", bytes.len(), echo_setup::integrity::digest(&bytes))?;
        return Ok(input);
    }
    Ok(input.to_vec())
}

pub(crate) fn stage_child(operation: &OsStr) -> io::Result<()> {
    let root = std::env::current_dir()?;
    let harness = find(&root).ok_or_else(|| io::Error::other("missing receiver fixture"))?;
    let mut input = Vec::new();
    io::stdin().read_to_end(&mut input)?;
    if operation == "receive" {
        let path = std::env::args()
            .nth(1)
            .ok_or_else(|| io::Error::other("missing receive path"))?;
        fs::write(root.join("receive-length"), input.len().to_string())?;
        transact(&root, &harness, &format!("receive /{path}"), Some(&input))?;
        fs::copy(
            root.join(path).join("bin/codex-app-server"),
            root.join("received-app-server"),
        )?;
    } else if operation == "config-write" {
        fs::write(root.join("received-config"), &input)?;
        transact(&root, &harness, "config-write", Some(&input))?;
    } else {
        return Err(io::Error::other("unknown device fixture operation"));
    }
    Ok(())
}

pub(crate) fn shell(root: &Path, harness: &Path, command: &str) -> io::Result<bool> {
    if command.starts_with("for p in /data/local/echo/bin/.install ") {
        let owner = if root.join(INSTALL).exists() { "a2" } else { "legacy" };
        writeln!(io::stdout(), "{owner}")?;
    } else if command.starts_with("set -e; test ! -L /data/local; ") {
        private_dir(&quoted(root, command)?)?;
    } else if command.starts_with("umask 077; mkdir -p '/data/local/echo-setup-") {
        let bin = quoted(root, command)?;
        private_dir(bin.parent().ok_or_else(|| io::Error::other("missing fixture parent"))?)?;
        private_dir(&bin)?;
    } else if command.starts_with("chmod 755 '/data/local/echo-setup-") {
        fs::set_permissions(quoted(root, command)?, fs::Permissions::from_mode(0o755))?;
    } else if command.contains(" install --magiskpolicy ") {
        let stage = command
            .split_once(" --stage ")
            .ok_or_else(|| io::Error::other("missing stage"))?
            .1
            .split('\'')
            .nth(1)
            .ok_or_else(|| io::Error::other("missing stage path"))?;
        let config = root.join(stage.trim_start_matches('/')).join(".host-config");
        if config.exists() {
            fs::copy(config, root.join("received-config"))?;
        }
        transport(root, harness, &format!("activate {stage}"))?;
    } else if command.starts_with("rm -rf '/data/local/echo-setup-") {
        fs::remove_dir_all(quoted(root, command)?)?;
    } else if command == "cat /proc/sys/kernel/random/boot_id" {
        let boot = boot_count(root)?;
        writeln!(io::stdout(), "00000000-0000-0000-0000-{boot:012x}")?;
    } else if command == "reboot" {
        fs::write(root.join("boot-count"), (boot_count(root)? + 1).to_string())?;
    } else if command.starts_with("if test -f /data/local/echo/bin/echo-screen.apk;") {
        let legacy = root.join("data/local/echo/bin/echo-screen.apk").is_file();
        writeln!(io::stdout(), "{}", if legacy { 1 } else { 2 })?;
    } else if let Some((_, operation)) = command.split_once("/data/local/echo/bin/boot install --host ") {
        if matches!(
            operation,
            "owner"
                | "startup"
                | "status"
                | "start"
                | "rollback"
                | "uninstall"
                | "uninstall --purge"
                | "finish-retirement"
                | "request-park"
                | "reclaim-caches"
                | "prepare-screen"
        ) || operation.starts_with("update ")
        {
            transport(root, harness, operation)?;
        } else {
            return Ok(false);
        }
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(path)
}

fn boot_count(root: &Path) -> io::Result<u64> {
    fs::read_to_string(root.join("boot-count"))?
        .parse()
        .map_err(io::Error::other)
}

fn quoted(root: &Path, command: &str) -> io::Result<PathBuf> {
    let path = command
        .rsplit_once('\'')
        .and_then(|(prefix, _)| prefix.rsplit_once('\''))
        .map(|(_, path)| path)
        .ok_or_else(|| io::Error::other("missing fake stage"))?;
    stage(root, path)
}

fn stage(root: &Path, path: &str) -> io::Result<PathBuf> {
    let value = path
        .strip_prefix("/data/local/echo-setup-")
        .ok_or_else(|| io::Error::other("unexpected stage"))?;
    if !value.split('/').all(|part| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }) {
        return Err(io::Error::other("invalid stage"));
    }
    Ok(root.join("data/local").join(format!("echo-setup-{value}")))
}

pub(crate) fn push(root: &Path, source: &Path, target: &str) -> io::Result<()> {
    let remote = stage(root, target)?;
    if source.is_file() {
        fs::copy(source, &remote)?;
        damage(root, &remote, target)
    } else {
        copy_tree(source, &remote)
    }
}

fn damage(root: &Path, remote: &Path, target: &str) -> io::Result<()> {
    if target.ends_with("/bin/echo-bridge") {
        if root.join("candidate-symlink").exists() {
            let outside = root.join("substituted-candidate");
            fs::rename(remote, &outside)?;
            std::os::unix::fs::symlink(outside, remote)?;
        } else if root.join("bundle-mode").exists() {
            let bundle = remote
                .ancestors()
                .nth(2)
                .ok_or_else(|| io::Error::other("missing bundle"))?;
            fs::set_permissions(bundle, fs::Permissions::from_mode(0o755))?;
        } else if root.join("candidate-digest").exists() {
            let mut bytes = fs::read(remote)?;
            bytes[0] ^= 1;
            fs::write(remote, bytes)?;
        }
    } else if target.ends_with("/.release-input") {
        let mut bytes = fs::read(remote)?;
        if root.join("frame-short").exists() {
            bytes.pop();
        } else if root.join("frame-digest").exists() || root.join("manifest-digest").exists() {
            let manifest_len = u64::from_le_bytes(bytes[..8].try_into().map_err(io::Error::other)?);
            bytes[16 + usize::try_from(manifest_len).map_err(io::Error::other)?] ^= 1;
        } else {
            return Ok(());
        }
        fs::write(remote, bytes)?;
    }
    Ok(())
}

fn copy_tree(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let path = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &path)?;
        } else {
            fs::copy(entry.path(), path)?;
        }
    }
    Ok(())
}
