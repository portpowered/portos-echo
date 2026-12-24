//! A bounded native process boundary; never forward adb output to diagnostics.
pub(crate) mod process;

use crate::cli::InstallPath;
use crate::{Failure, Result};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

#[derive(Clone)]
pub struct Adb {
    executable: PathBuf,
    serial: Option<OsString>,
    owner: InstallPath,
}

impl Adb {
    pub fn discover(explicit: Option<&Path>) -> Result<Self> {
        let executable = if let Some(path) = explicit {
            path.is_file().then(|| path.to_path_buf())
        } else {
            candidates().into_iter().find(|path| path.is_file())
        }
        .ok_or(Failure("adb_required"))?;
        Ok(Self {
            executable,
            serial: None,
            owner: InstallPath::Legacy,
        })
    }

    pub async fn select(&mut self, requested: Option<&OsStr>) -> Result<()> {
        self.select_ready(requested).await?;
        self.require_legacy().await
    }

    pub async fn require_legacy(&self) -> Result<()> {
        self.shell("test -x /data/local/hassmic/runas")
            .await
            .map_err(|_| Failure("hassmic_required"))?;
        Ok(())
    }

    pub(crate) fn owner(&self) -> InstallPath {
        self.owner
    }

    pub(crate) fn set_a2(&mut self) {
        self.owner = InstallPath::A2;
    }

    pub(crate) async fn installed_owner(&mut self) -> Result<InstallPath> {
        const PROBE: &str = "for p in /data/local/echo/bin/.install /data/local/echo/bin/boot /data/local/echo/bin/current /data/local/echo/bin/previous /system/etc/init/portos-echo.rc /system/etc/init/portos-echo.retiring /system/etc/init/.portos-echo /vendor/etc/selinux/.portos-echo; do if test -e \"$p\" || test -L \"$p\"; then echo a2; exit; fi; done; echo legacy";
        match self.shell(PROBE).await?.as_str() {
            "legacy\n" => {
                self.owner = InstallPath::Legacy;
                Ok(InstallPath::Legacy)
            }
            "a2\n" => {
                self.set_a2();
                self.script("owner")
                    .await
                    .and_then(|(ok, version)| {
                        let version = version.strip_suffix('\n').unwrap_or_default();
                        if ok && crate::version::normalized(version).as_deref() == Some(version) {
                            Ok(InstallPath::A2)
                        } else {
                            Err(Failure("a2_owner_unverified"))
                        }
                    })
                    .map_err(|_| Failure("a2_owner_unverified"))
            }
            _ => Err(Failure("a2_owner_unverified")),
        }
    }

    pub async fn select_ready(&mut self, requested: Option<&OsStr>) -> Result<()> {
        let devices = self.call(&[OsString::from("devices")]).await?;
        self.serial = Some(select_device(&devices, requested)?);
        Ok(())
    }

    pub async fn shell(&self, command: &str) -> Result<String> {
        self.call(&[OsString::from("shell"), OsString::from(command)]).await
    }

    /// Text-safe private input travels only on stdin, never in argv or diagnostics.
    pub async fn shell_input(&self, command: &str, input: &[u8]) -> Result<()> {
        let (success, _) = self
            .execute(
                &[OsString::from("shell"), OsString::from(command)],
                Some(input),
                Duration::from_secs(60),
            )
            .await?;
        if !success {
            return Err(Failure("adb_failed"));
        }
        Ok(())
    }

    pub(crate) async fn stage_input(&self, command: &str, input: &[u8]) -> Result<()> {
        let args = ["shell".into(), "-T".into(), command.into()];
        let (success, output) = self.execute(&args, Some(input), Duration::from_secs(120)).await?;
        if success && output == "release staged\n" {
            Ok(())
        } else {
            Err(Failure("a2_stage_failed"))
        }
    }

    pub(crate) async fn wifi(&self, command: &str, input: Option<&[u8]>) -> Result<(bool, String)> {
        let mut args = vec![OsString::from("shell"), OsString::from("-T")];
        if input.is_none() {
            args.push(OsString::from("-n"));
        }
        args.push(OsString::from(command));
        self.execute(&args, input, Duration::from_secs(600)).await
    }

    pub async fn push(&self, local: &Path, remote: &str) -> Result<()> {
        self.call(&[
            OsString::from("push"),
            local.as_os_str().to_owned(),
            OsString::from(remote),
        ])
        .await?;
        Ok(())
    }

    pub(crate) async fn pull(&self, remote: &str, local: &Path) -> Result<()> {
        self.call(&["pull".into(), remote.into(), local.as_os_str().to_owned()])
            .await
            .map(drop)
    }

    pub async fn forward(&self, arguments: &[OsString]) -> Result<String> {
        let mut argv = vec![OsString::from("forward")];
        argv.extend_from_slice(arguments);
        let (success, output) = self
            .execute(&argv, None, Duration::from_secs(10))
            .await
            .map_err(|_| Failure("setup_forward_failed"))?;
        if !success {
            return Err(Failure("setup_forward_failed"));
        }
        Ok(output)
    }

    pub async fn remove_forward(&self, local: u16, remote: u16) -> Result<()> {
        let local = format!("tcp:{local}");
        let remote = format!("tcp:{remote}");
        let listing = self.forward(&[OsString::from("--list")]).await?;
        let mut found = false;
        for line in listing.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() != 3 {
                return Err(Failure("setup_forward_cleanup_failed"));
            }
            if fields[1] == local {
                if found || self.serial.as_deref() != Some(OsStr::new(fields[0])) || fields[2] != remote {
                    return Err(Failure("setup_forward_cleanup_failed"));
                }
                found = true;
            }
        }
        if found {
            self.forward(&[OsString::from("--remove"), OsString::from(local)])
                .await?;
        }
        Ok(())
    }

    async fn call(&self, arguments: &[OsString]) -> Result<String> {
        let (success, output) = self.execute(arguments, None, Duration::from_secs(600)).await?;
        if !success {
            return Err(Failure("adb_failed"));
        }
        Ok(output)
    }

    // Streaming avoids host command-line limits and never places a host path on Android.
    pub async fn script(&self, operation: &str) -> Result<(bool, String)> {
        if self.owner == InstallPath::A2 {
            return self
                .execute(
                    &[OsString::from("shell"), OsString::from(a2_command(operation))],
                    None,
                    Duration::from_secs(600),
                )
                .await;
        }
        self.adapter(operation).await
    }

    pub(crate) async fn adapter(&self, operation: &str) -> Result<(bool, String)> {
        self.execute(
            &[
                OsString::from("shell"),
                OsString::from(format!("sh -s -- --device {operation}")),
            ],
            Some(crate::DEVICE_SCRIPT.as_bytes()),
            Duration::from_secs(600),
        )
        .await
    }

    /// Run the installer-owned, read-only projection with the already validated trace cursor.
    pub(crate) async fn setup_trace(&self, cursor: &str, script: &str) -> Result<String> {
        let owner = if self.owner == InstallPath::A2 { "a2" } else { "legacy" };
        let command = format!("sh -s -- /data/local {owner} '{cursor}'");
        let unavailable = Failure("setup_wake_unavailable");
        let (success, output) = self
            .execute(
                &["shell".into(), command.into()],
                Some(script.as_bytes()),
                Duration::from_secs(600),
            )
            .await
            .map_err(|_| unavailable)?;
        if success { Ok(output) } else { Err(unavailable) }
    }

    async fn execute(&self, arguments: &[OsString], input: Option<&[u8]>, budget: Duration) -> Result<(bool, String)> {
        let (success, output, _) = Box::pin(self.run(arguments, input, budget, false)).await?;
        Ok((success, output))
    }

    /// Runs a device command and also returns its stderr, only for matching
    /// the native installer's fixed diagnostics; it is never printed.
    pub(crate) async fn shell_diagnosed(&self, command: &str) -> Result<(bool, String, String)> {
        let arguments = [OsString::from("shell"), OsString::from(command)];
        Box::pin(self.run(&arguments, None, Duration::from_secs(600), true)).await
    }

    async fn run(
        &self,
        arguments: &[OsString],
        input: Option<&[u8]>,
        budget: Duration,
        diagnosed: bool,
    ) -> Result<(bool, String, String)> {
        // Windows adb may read stdin in text mode. Binary files use adb sync.
        if input.is_some_and(|bytes| !text_safe(bytes)) {
            return Err(Failure("adb_failed"));
        }
        let mut command = Command::new(&self.executable);
        if let Some(serial) = &self.serial {
            command.arg("-s").arg(serial);
        }
        process::shield_forward(&mut command, arguments);
        let mut child = command
            .args(arguments)
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(if diagnosed { Stdio::piped() } else { Stdio::null() })
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| Failure("adb_failed"))?;
        let stdout = child.stdout.take().ok_or(Failure("adb_failed"))?;
        let stdin = child.stdin.take();
        let stderr = child.stderr.take();
        let operation = async {
            let diagnostic = async move {
                match stderr {
                    Some(stderr) => read_output(stderr).await,
                    None => Ok(String::new()),
                }
            };
            let ((), output, diagnostic) =
                tokio::try_join!(write_input(stdin, input), read_output(stdout), diagnostic)?;
            let success = child.wait().await.map_err(|_| Failure("adb_failed"))?.success();
            Ok((success, output, diagnostic))
        };
        tokio::time::timeout(budget, operation)
            .await
            .map_err(|_| Failure("adb_timeout"))?
    }
}

fn text_safe(bytes: &[u8]) -> bool {
    !bytes.iter().any(|byte| matches!(byte, b'\r' | 0x1a))
}

const BIN: &str = "/data/local/echo/bin";
const BOOT: &str = "/data/local/echo/bin/boot";

pub(crate) fn a2_command(operation: &str) -> String {
    format!("{}exec {BOOT} install --host {operation}", boot_guard())
}

/// Android 7.1 has no `sha256sum`. There a function of that name hashes stdin
/// with the installed `bin/boot`, under the same guard; elsewhere it is unset.
pub(crate) fn a2_sha256() -> String {
    format!(
        "command -v sha256sum >/dev/null || sha256sum() {{ {}{BOOT} install --sha256; }}; ",
        boot_guard()
    )
}

fn boot_guard() -> String {
    // `boot` is one file, or a second link to the current or previous release
    // in the same root-owned directory; never a link from anywhere else.
    format!(
        "for p in /data/local/echo {BIN}; do test ! -L \"$p\" && test -d \"$p\" \
        && test \"$(stat -c %u:%g:%a \"$p\")\" = 0:0:755 || exit 1; done; \
        test ! -L {BOOT} && test -f {BOOT} || exit 1; \
        case \"$(stat -c %u:%g:%h:%a {BOOT})\" in 0:0:1:755) ;; \
        0:0:2:755) test {BOOT} -ef {BIN}/current || test {BOOT} -ef {BIN}/previous || exit 1 ;; \
        *) exit 1 ;; esac; "
    )
}

async fn write_input(stdin: Option<tokio::process::ChildStdin>, input: Option<&[u8]>) -> Result<()> {
    if let (Some(mut stdin), Some(input)) = (stdin, input) {
        stdin.write_all(input).await.map_err(|_| Failure("adb_failed"))?;
        stdin.shutdown().await.map_err(|_| Failure("adb_failed"))?;
    }
    Ok(())
}

async fn read_output(stdout: impl AsyncRead + Unpin) -> Result<String> {
    let mut bytes = Vec::new();
    stdout
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| Failure("adb_failed"))?;
    if bytes.len() > 1024 * 1024 {
        return Err(Failure("adb_output_limit"));
    }
    String::from_utf8(bytes)
        .map(|text| text.replace("\r\n", "\n"))
        .map_err(|_| Failure("adb_failed"))
}

fn candidates() -> Vec<PathBuf> {
    let name = if cfg!(windows) { "adb.exe" } else { "adb" };
    let mut paths = std::env::var_os("PATH").map_or_else(Vec::new, |value| {
        std::env::split_paths(&value).map(|root| root.join(name)).collect()
    });
    for variable in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(root) = std::env::var_os(variable) {
            paths.push(PathBuf::from(root).join("platform-tools").join(name));
        }
    }
    if let Some(root) = std::env::var_os("LOCALAPPDATA") {
        paths.push(PathBuf::from(root).join("Android/Sdk/platform-tools").join(name));
    }
    if let Some(root) = std::env::var_os("HOME") {
        paths.push(PathBuf::from(root).join("Android/Sdk/platform-tools").join(name));
    }
    paths
}

/// Device identities stay opaque and are used only as a native argv element.
pub fn select_device(output: &str, requested: Option<&OsStr>) -> Result<OsString> {
    let mut lines = output.lines();
    if lines.next() != Some("List of devices attached") {
        return Err(Failure("device_selection_failed"));
    }
    let devices: Vec<_> = lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .collect();
    let selected = if let Some(requested) = requested {
        let matches: Vec<_> = devices
            .iter()
            .filter(|parts| parts.first().is_some_and(|v| OsStr::new(v) == requested))
            .collect();
        if matches.len() != 1 {
            return Err(Failure("device_selection_failed"));
        }
        matches[0]
    } else {
        if devices.len() != 1 {
            return Err(Failure("exactly_one_device_required"));
        }
        &devices[0]
    };
    if selected.len() != 2 || selected[1] != "device" {
        return Err(Failure("device_not_ready"));
    }
    Ok(OsString::from(selected[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdin_preserves_lf_shell_and_rejects_windows_text_mode_control_bytes() {
        assert!(text_safe(crate::DEVICE_SCRIPT.as_bytes()));
        assert!(text_safe(b"\"\\u001a\\r\"\n"));
        assert!(!text_safe(b"line\r\n"));
        assert!(!text_safe(b"prefix\x1asuffix"));
    }

    #[cfg(unix)]
    #[test]
    fn a2_guard_runs_boot_only_as_its_own_file_or_a_release_link() {
        use std::os::unix::fs::PermissionsExt as _;
        struct Root(std::path::PathBuf);
        impl Drop for Root {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        impl Root {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
        }
        let root = Root(std::env::temp_dir().join(format!("echo-setup-a2-guard-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(root.path());
        let bin = root.path().join("data/local/echo/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for dir in [bin.parent().unwrap(), bin.as_path()] {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let file = |name: &str| {
            let path = bin.join(name);
            std::fs::write(&path, b"release").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        // Ownership is the device's; the layout and link checks run as written.
        let guard = || {
            let command = a2_command("owner")
                .replace("/data/local", &root.path().join("data/local").display().to_string())
                .replace(
                    &format!("exec {} install --host owner", bin.join("boot").display()),
                    "echo ok",
                );
            let shim = format!(
                "stat() {{ format=$2; shift 2; command stat -c \"0:0:${{format#%u:%g:}}\" \"$@\"; }}; {command}"
            );
            let output = std::process::Command::new("sh").args(["-c", &shim]).output().unwrap();
            output.status.success() && output.stdout == b"ok\n"
        };
        let current = file("current");
        let boot = file("boot");
        assert!(guard(), "a file of its own");
        std::fs::remove_file(&boot).unwrap();
        std::fs::hard_link(&current, &boot).unwrap();
        assert!(guard(), "a second link to current");
        std::fs::remove_file(&current).unwrap();
        std::fs::rename(&boot, bin.join("previous")).unwrap();
        std::fs::hard_link(bin.join("previous"), &boot).unwrap();
        assert!(guard(), "a second link to previous");

        std::fs::remove_file(bin.join("previous")).unwrap();
        std::fs::hard_link(&boot, root.path().join("elsewhere")).unwrap();
        assert!(!guard(), "a second link outside the release directory");
        std::fs::remove_file(root.path().join("elsewhere")).unwrap();
        std::fs::hard_link(&boot, bin.join("next")).unwrap();
        assert!(!guard(), "a second link under another name");
        file("current");
        std::fs::hard_link(&boot, bin.join("previous")).unwrap();
        assert!(!guard(), "a third link");
    }

    #[test]
    fn selection_normalizes_native_adb_line_endings() -> Result<()> {
        for newline in ["\n", "\r\n"] {
            let output = format!("List of devices attached{newline}SYNTHETIC-DEVICE\tdevice{newline}{newline}");
            assert_eq!(select_device(&output, None)?, OsString::from("SYNTHETIC-DEVICE"));
        }
        Ok(())
    }

    #[test]
    fn selection_requires_one_ready_device_or_exact_selection() -> Result<()> {
        let output = "List of devices attached\nSYNTHETIC-A\tdevice\nSYNTHETIC-B\tdevice\n";
        assert_eq!(select_device(output, None), Err(Failure("exactly_one_device_required")));
        assert_eq!(
            select_device(output, Some(OsStr::new("SYNTHETIC-B")))?,
            OsString::from("SYNTHETIC-B")
        );
        assert_eq!(
            select_device(output, Some(OsStr::new("SYNTHETIC"))),
            Err(Failure("device_selection_failed"))
        );
        for state in ["offline", "unauthorized"] {
            assert_eq!(
                select_device(&format!("List of devices attached\nSYNTHETIC-A\t{state}\n"), None),
                Err(Failure("device_not_ready"))
            );
        }
        assert_eq!(
            select_device("List of devices attached\n", None),
            Err(Failure("exactly_one_device_required"))
        );
        Ok(())
    }
}
