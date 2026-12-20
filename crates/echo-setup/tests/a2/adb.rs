//! Controlled responses to the rooted A2 adb operations.
use super::{account_reply, notify, projection_read, status_reply};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

#[cfg(target_os = "linux")]
#[path = "adb/driver.rs"]
pub(super) mod driver;

pub(super) fn shell(root: &Path, command: &str) -> io::Result<bool> {
    if fixture_transport(root, command)? {
        return Ok(true);
    }
    if command.starts_with("umask 077; mkdir -p '/data/local/echo-setup-")
        || command.starts_with("chmod 755 '/data/local/echo-setup-")
    {
        return no_sha256sum(root, command).map(|()| true);
    }
    if command.starts_with("if test -f /data/local/echo/bin/echo-screen.apk;") {
        writeln!(
            io::stdout(),
            "{}",
            if root.join("native-release").exists() { 2 } else { 1 }
        )?;
        return Ok(true);
    }
    if command.starts_with("for p in /data/local/echo/bin/.install ") {
        let owner = if root.join("a2-installed").exists() {
            "a2"
        } else {
            "legacy"
        };
        writeln!(io::stdout(), "{owner}")?;
        return Ok(true);
    }
    if command == "id -ru && id -u" {
        let effective = if root.join("not-root").exists() { 2000 } else { 0 };
        writeln!(io::stdout(), "0\n{effective}")?;
        return Ok(true);
    }
    if command == "cat /proc/sys/kernel/random/boot_id" {
        let boot = u8::from(root.join("rebooted").exists());
        writeln!(io::stdout(), "00000000-0000-0000-0000-00000000000{boot}")?;
        return Ok(true);
    }
    if command == "reboot" {
        fs::write(root.join("rebooted"), b"")?;
        return Ok(true);
    }
    if command == "getprop sys.boot_completed" {
        writeln!(io::stdout(), "1")?;
        return Ok(true);
    }
    if repair(root, command)? || pending_retirement(root, command)? {
        return Ok(true);
    }
    if command.contains(" install --magiskpolicy ") {
        if root.join("a2-install-failed").exists() {
            std::process::exit(1);
        }
        fs::write(root.join("a2-installed"), "0.2.0\n")?;
        fs::write(root.join("process-user"), "nobody")?;
        writeln!(io::stdout(), "echo-bridge install: installed")?;
        return Ok(true);
    }
    let Some((_, operation)) = command.split_once("/data/local/echo/bin/boot install --host ") else {
        return Ok(false);
    };
    installed(root, operation)?;
    Ok(true)
}

/// The Echo Show 5 2nd gen (Android 7.1 toybox) lacks these applets and
/// forms; with `cronos-toybox` a command using one fails as it would there.
pub(super) fn missing_on_cronos(root: &Path, command: &str) -> bool {
    let unguarded_sha256 = command.contains("sha256sum") && !command.contains("command -v sha256sum >/dev/null ||");
    let numeric_chgrp = command
        .match_indices("chgrp ")
        .any(|(at, word)| command[at + word.len()..].starts_with(|c: char| c.is_ascii_digit()));
    root.join("cronos-toybox").exists()
        && (unguarded_sha256
            || numeric_chgrp
            || ["awk", "ps -A -o", "stat -L"].iter().any(|form| command.contains(form)))
}

/// The staging probe's reply, folded into the stage `mkdir`: Android 7.1 has
/// no `sha256sum`.
pub(super) fn no_sha256sum(root: &Path, command: &str) -> io::Result<()> {
    if command.starts_with("umask 077; mkdir ") && root.join("no-sha256sum").exists() {
        writeln!(io::stdout(), "no-sha256sum")?;
    }
    Ok(())
}

/// The stage an update runs with the staged candidate's own installer.
pub(super) fn staged_update(command: &str) -> Option<&str> {
    command
        .rsplit_once("/bin/echo-bridge' install --host update '")
        .and_then(|(_, staged)| staged.strip_suffix('\''))
}

/// The never-ran probe and the staged binary's repair.
fn repair(root: &Path, command: &str) -> io::Result<bool> {
    if command.starts_with("h=/system/etc/init/portos-echo.rc; ") {
        let state = if root.join("repairable").exists() {
            "repairable"
        } else {
            "installed"
        };
        writeln!(io::stdout(), "{state}")?;
        return Ok(true);
    }
    if !command.contains(" install --repair ") {
        return Ok(false);
    }
    if root.join("a2-install-failed").exists() {
        std::process::exit(1);
    }
    fs::write(root.join("a2-installed"), "0.2.0\n")?;
    writeln!(io::stdout(), "echo-bridge install: repaired")?;
    Ok(true)
}

fn fixture_transport(root: &Path, command: &str) -> io::Result<bool> {
    let handled = capacity(root, command)?;
    #[cfg(target_os = "linux")]
    if !handled && let Some(harness) = driver::find(root) {
        return driver::shell(root, &harness, command);
    }
    if !handled && staged_update(command).is_some() && root.join("update-response").exists() {
        io::stdout().write_all(&fs::read(root.join("update-response"))?)?;
        return Ok(true);
    }
    Ok(handled)
}

fn capacity(root: &Path, command: &str) -> io::Result<bool> {
    if command == "sh -s -- --device install-free" && !root.join("free-kib").is_file() {
        io::copy(&mut io::stdin().lock(), &mut io::sink())?;
        writeln!(io::stdout(), "2097152")?;
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if matches!(
        command,
        "sh -s -- --device install-free" | "sh -s -- --device reclaim-caches"
    ) {
        driver::adapter(root, command)?;
        return Ok(true);
    }
    if !command.starts_with("sh -s -- --device install-capacity ") {
        return Ok(false);
    }
    #[cfg(target_os = "linux")]
    if root.join("free-kib").is_file() {
        driver::adapter(root, command)?;
        return Ok(true);
    }
    io::copy(&mut io::stdin().lock(), &mut io::sink())?;
    notify(root, "capacity-barrier", b"ready")?;
    if root.join("capacity-failed").exists() {
        std::process::exit(1);
    }
    let report = root.join("capacity");
    if report.exists() {
        io::stdout().write_all(&fs::read(report)?)?;
        return Ok(true);
    }
    writeln!(
        io::stdout(),
        "disk_free_kib=2097152\ncarry_present_bytes=0\ncarry_filtered_bytes=0\ncodex-home/.tmp_bytes=0\ncodex-home/cache_bytes=0\ncodex-home/logs_*.sqlite_bytes=0\nbridge.log_rotations_bytes=0\nbridge.trace_rotations_bytes=0"
    )?;
    Ok(true)
}

pub(super) fn receive_stage(root: &Path, command: &str) -> io::Result<()> {
    let input = super::read_input(root)?;
    #[cfg(target_os = "linux")]
    if let Some(harness) = driver::find(root) {
        return driver::stage_input(root, &harness, command, &input);
    }
    if command.contains("--host config-write") {
        fs::copy(root.join("staged-config"), root.join("last-private-input"))?;
        // It replaces the private bridge.toml that setup-config reads back.
        fs::copy(root.join("staged-config"), root.join("setup-config"))?;
    } else if !command.contains(" stage_file '") {
        fs::write(root.join("staged-input"), input)?;
    }
    writeln!(io::stdout(), "release staged")
}

fn installed(root: &Path, operation: &str) -> io::Result<()> {
    match operation {
        "owner" if root.join("retirement-pending").exists() => std::process::exit(1),
        "owner" => io::stdout().write_all(&fs::read(root.join("a2-installed"))?),
        "finish-retirement" => finish_retirement(root),
        "reclaim-caches" => std::process::exit(1),
        "startup" | "status" if root.join("needs-signin").exists() => writeln!(
            io::stdout(),
            "process=stopped\nprocess_user=unavailable\nuptime_seconds=unavailable\nhassmic_link=unavailable\nversion_current=0.2.0\nversion_previous=null"
        ),
        "startup" | "status" => status_reply(root),
        "start" | "request-park" => Ok(()),
        "recarry" => writeln!(io::stdout(), "echo-install: recarried 0"),
        "prepare-screen" if root.join("screen-prepare-fails").exists() => std::process::exit(1),
        "prepare-screen" => writeln!(io::stdout(), "screen ready"),
        "ensure-signin" | "signin" | "link" | "api-key-status" | "stop" => {
            account_reply(root, &format!("sh -s -- --device {operation}"))?;
            Ok(())
        }
        "setup-config" | "setup-pairing" | "doctor" => {
            projection_read(root, &format!("sh -s -- --device {operation}"))?;
            Ok(())
        }
        "confirm-cursor" => {
            let cursor = fs::read_to_string(root.join("confirm-cursor"))?;
            writeln!(
                io::stdout(),
                "{}",
                cursor
                    .lines()
                    .next()
                    .ok_or_else(|| io::Error::other("missing cursor"))?
            )
        }
        value if value.starts_with("confirm-check ") => {
            notify(root, "wake-barrier", b"ready")?;
            io::stdout().write_all(&fs::read(root.join("confirm-evidence"))?)
        }
        value if value.starts_with("api-key-write ") || value == "config-write" => {
            fs::write(root.join("last-private-input"), super::read_input(root)?)
        }
        _ => Err(io::Error::other("unknown A2 operation")),
    }
}

/// The retirement probe names the pending operation, if any.
fn pending_retirement(root: &Path, command: &str) -> io::Result<bool> {
    if !command.starts_with("r=/data/local/echo/bin/.install/receipt.json; ") {
        return Ok(false);
    }
    let pending = fs::read_to_string(root.join("retirement-pending")).unwrap_or_else(|_| "none".to_owned());
    writeln!(io::stdout(), "{pending}")?;
    Ok(true)
}

/// A pending retirement finishes only on a boot after the one that retired it.
fn finish_retirement(root: &Path) -> io::Result<()> {
    if !root.join("rebooted").exists() {
        writeln!(
            io::stderr(),
            "echo-bridge install: reboot into the restored install before finishing"
        )?;
        std::process::exit(1);
    }
    fs::remove_file(root.join("retirement-pending"))?;
    fs::remove_file(root.join("a2-installed"))?;
    writeln!(io::stdout(), "retired")
}
