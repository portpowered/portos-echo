//! The Echo's time zone, taken from this PC's. Amazon's own setup sets it, but
//! the A2 install takes Alexa over, so an Echo left on GMT would show GMT
//! on its clock. The step never fails an install or update.
//!
//! Only a device zone that is empty or UTC/GMT is replaced: a zone already
//! chosen on the Echo is kept. A zone the device's tzdata does not list is
//! not set, since Android reads an unknown zone as GMT.
//!
//! Live apply, from adbd's root shell (Android 7.1 cronos, 9 athena): the
//! installer writes `persist.sys.timezone`, then sends `TIMEZONE_CHANGED`.
//! The activity manager treats a root caller as the system for this
//! protected broadcast. It first tells every running process to reset its
//! default zone (`ActivityThread.updateTimeZone`), and Java then reads the
//! property again. The `WebView`'s `TimeZoneMonitor` hears the broadcast and
//! moves ICU and V8 to the new default, so the screen's next tick shows local
//! time. This is what `AlarmManager.setTimeZone` does, except the kernel zone,
//! which only FAT timestamps use. The property also holds after a reboot.
use crate::adb::Adb;
use std::time::Duration;

const BUDGET: Duration = Duration::from_secs(30);
const READ: &str = "getprop persist.sys.timezone";

/// What Android shows as UTC: what an Echo without Amazon's setup has.
const UNSET: [&str; 19] = [
    "",
    "GMT",
    "UTC",
    "UCT",
    "Universal",
    "Zulu",
    "Greenwich",
    "GMT0",
    "GMT+0",
    "GMT-0",
    "Etc/GMT",
    "Etc/UTC",
    "Etc/UCT",
    "Etc/Universal",
    "Etc/Zulu",
    "Etc/Greenwich",
    "Etc/GMT0",
    "Etc/GMT+0",
    "Etc/GMT-0",
];

/// tzdata files on Android 7.1 to 9, the updated copy first.
const TZDATA: &str = "/data/misc/zoneinfo/current/tzdata /system/usr/share/zoneinfo/tzdata";

/// An IANA name: letters, digits, `/`, `_`, `+` and `-`, so it is safe in
/// single quotes and names no path outside the zone list.
fn valid(zone: &str) -> bool {
    (1..=64).contains(&zone.len())
        && !zone.starts_with('/')
        && !zone.ends_with('/')
        && zone
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/_+-".contains(&byte))
}

/// The zone to set, or `None` to leave the device as it is.
fn plan<'a>(host: Option<&'a str>, device: &str) -> Option<&'a str> {
    let host = host.filter(|zone| valid(zone) && !UNSET.contains(zone))?;
    let device = device.trim_end_matches(['\r', '\n']);
    UNSET.contains(&device).then_some(host)
}

/// This PC's IANA zone. On Unix a `TZ` that names a zone wins over
/// `/etc/localtime`; Windows maps its own zone to the IANA name.
fn host_zone() -> Option<String> {
    #[cfg(unix)]
    if let Some(zone) = std::env::var("TZ")
        .ok()
        .map(|tz| tz.trim_start_matches(':').to_owned())
        .filter(|zone| valid(zone))
    {
        return Some(zone);
    }
    iana_time_zone::get_timezone().ok()
}

/// Sets `zone` only if the device's tzdata lists it, reads it back, then tells
/// running apps. Prints `set`, `set-stale` (no broadcast: apps see it when
/// they restart), `unknown` or `failed`.
fn set_command(zone: &str) -> String {
    format!(
        "z='{zone}'; for f in {TZDATA}; do test -f \"$f\" && grep -qF \"$z\" \"$f\" || continue; \
        setprop persist.sys.timezone \"$z\"; test \"$(getprop persist.sys.timezone)\" = \"$z\" \
        || {{ echo failed; exit 0; }}; am broadcast -a android.intent.action.TIMEZONE_CHANGED \
        --es time-zone \"$z\" 2>&1 | grep -q 'Broadcast completed' && echo set || echo set-stale; \
        exit 0; done; echo unknown"
    )
}

/// The line the installer prints for a device reply, if any.
fn report(zone: &str, reply: &str) -> Option<String> {
    Some(match reply {
        "set\n" => format!("Echo time zone: set to {zone}, this PC's."),
        "set-stale\n" => format!("Echo time zone: set to {zone}, this PC's; the screen shows it after a restart."),
        "unknown\n" => format!("Echo time zone: this PC's zone {zone} is unknown to the Echo; left unchanged."),
        _ => return None,
    })
}

/// Gives an Echo on UTC this PC's zone. Any adb failure leaves it unchanged
/// and quiet; what was set is reported through `instruct`. An output failure
/// is left to the installer's next line, so this step never fails a run.
pub(super) async fn apply(adb: &Adb, instruct: impl FnOnce(&str) -> crate::Result<()>) {
    let host = host_zone();
    let Ok(Ok(device)) = tokio::time::timeout(BUDGET, adb.shell(READ)).await else {
        return;
    };
    let Some(zone) = plan(host.as_deref(), &device) else {
        return;
    };
    let Ok(Ok(reply)) = tokio::time::timeout(BUDGET, adb.shell(&set_command(zone))).await else {
        return;
    };
    if let Some(line) = report(zone, &reply) {
        let _ = instruct(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_utc_echo_takes_the_pc_zone_and_a_chosen_zone_is_kept() {
        let pacific = Some("America/Los_Angeles");
        for unset in ["\n", "GMT\n", "UTC\r\n", "Etc/UTC\n"] {
            assert_eq!(plan(pacific, unset), Some("America/Los_Angeles"), "{unset:?}");
        }
        // A zone chosen on the Echo, the same zone, or a reply that is no zone.
        for kept in ["Europe/Berlin\n", "America/Los_Angeles\n", "SYNTHETIC REPLY\n"] {
            assert_eq!(plan(pacific, kept), None, "{kept:?}");
        }
        // An unknown, UTC or unsafe host zone sets nothing.
        for host in [
            None,
            Some("UTC"),
            Some("Etc/UTC"),
            Some(""),
            Some("a'b"),
            Some("/etc/x"),
            Some("../x"),
        ] {
            assert_eq!(plan(host, "\n"), None, "{host:?}");
        }
        assert_eq!(plan(Some("Etc/GMT+8"), "GMT\n"), Some("Etc/GMT+8"));
    }

    /// Runs the set command under `/bin/sh` with stub `getprop`, `setprop` and
    /// `am`; returns its output, the property and the broadcasts sent.
    #[cfg(unix)]
    fn run_set(zone: &str, listed: &str, setprop: &str, am: &str) -> std::io::Result<(String, String, String)> {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("echo-setup-tz-{}-{}", std::process::id(), zone.len()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin)?;
        std::fs::write(root.join("tzdata"), format!("tzdata2016j\0{listed}\0\0"))?;
        std::fs::write(root.join("prop"), "GMT")?;
        let prop = root.join("prop");
        let sent = root.join("sent");
        for (name, body) in [
            ("getprop", format!("cat '{}'", prop.display())),
            ("setprop", setprop.replace("PROP", &prop.display().to_string())),
            ("am", format!("echo \"$*\" >> '{}'; {am}", sent.display())),
        ] {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n"))?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        let command = set_command(zone).replace(TZDATA, &format!("{0}/missing {0}/tzdata", root.display()));
        let output = std::process::Command::new("/bin/sh")
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .arg("-c")
            .arg(command)
            .output()?;
        let read = |path: &std::path::Path| std::fs::read_to_string(path).unwrap_or_default();
        let result = (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            read(&prop),
            read(&sent),
        );
        std::fs::remove_dir_all(&root)?;
        Ok(result)
    }

    #[cfg(unix)]
    #[test]
    fn the_set_command_sets_a_listed_zone_and_tells_running_apps() -> std::io::Result<()> {
        let zone = "America/Los_Angeles";
        let store = "printf %s \"$2\" > 'PROP'";
        let done = "echo 'Broadcast completed: result=0'";
        let broadcast = "broadcast -a android.intent.action.TIMEZONE_CHANGED --es time-zone America/Los_Angeles\n";
        assert_eq!(
            run_set(zone, zone, store, done)?,
            ("set\n".into(), zone.into(), broadcast.into())
        );
        // A refused broadcast still leaves the property for the next start.
        assert_eq!(
            run_set(zone, zone, store, "exit 1")?,
            ("set-stale\n".into(), zone.into(), broadcast.into())
        );
        // A zone the tzdata lacks, or a property that does not take, is left.
        assert_eq!(
            run_set(zone, "Europe/Berlin", store, done)?,
            ("unknown\n".into(), "GMT".into(), String::new())
        );
        assert_eq!(
            run_set(zone, zone, "true", done)?,
            ("failed\n".into(), "GMT".into(), String::new())
        );
        Ok(())
    }

    #[test]
    fn only_a_known_reply_is_reported() {
        let zone = "America/Los_Angeles";
        assert_eq!(
            report(zone, "set\n").as_deref(),
            Some("Echo time zone: set to America/Los_Angeles, this PC's.")
        );
        assert!(report(zone, "set-stale\n").is_some_and(|line| line.ends_with("after a restart.")));
        assert!(report(zone, "unknown\n").is_some_and(|line| line.ends_with("left unchanged.")));
        for quiet in ["failed\n", "", "SYNTHETIC REPLY\n"] {
            assert_eq!(report(zone, quiet), None, "{quiet:?}");
        }
    }
}
