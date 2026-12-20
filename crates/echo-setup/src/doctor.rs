//! Read-only diagnostic checks; external observations never become diagnostics.
use crate::{
    Failure,
    adb::Adb,
    cli::{InstallPath, Options},
};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    future::Future,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

mod camera;

const CHECKS: [(&str, &str); 8] = [
    ("adb", "Install Android platform-tools or select --adb PATH."),
    (
        "device",
        "Connect and authorize one device or select a ready device with --serial.",
    ),
    ("hassmic", "Install hassmic separately and check its runas helper."),
    (
        "egress",
        "Check device DNS, TCP port 443 and egress as the bridge identity (nobody 3990,inet,input); nc is required.",
    ),
    ("clock", "Set the device clock within five minutes of the host clock."),
    ("disk_free", "Free at least 256 MiB on the device data partition."),
    (
        "process_user",
        "Start the installed bridge as nobody; stop and reinstall any unsafe process.",
    ),
    ("camera", camera::FIX),
];
const CAMERA: usize = 7;

/// Each device round trip has its own limit, within `--timeout-seconds`. The
/// Echo Show 5 takes seconds per round trip, so the five of them together
/// outlast one short shared limit on a healthy device. The camera check's
/// still and stream take at most 11 s on the bridge, well within its own.
const STEP_LIMIT: Duration = Duration::from_secs(60);
const TIMED_OUT: &str = "Timed out waiting for the device, so this check has no result. Run doctor again or pass a larger --timeout-seconds.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Passed,
    /// The check ran and found the user's choice, not a fault: a closed shutter.
    Warned,
    Failed,
    TimedOut,
}

/// Why observation ended before every check had a verdict.
enum Stop {
    Failed(Failure),
    TimedOut,
}

/// The reads doctor makes, each one bounded device round trip.
trait Device {
    async fn ready(&mut self, serial: Option<&OsStr>) -> crate::Result<()>;
    async fn installed(&mut self) -> crate::Result<()>;
    fn path(&self) -> InstallPath;
    async fn doctor(&self) -> crate::Result<(bool, String)>;
    async fn auth_mode(&self) -> &'static str;
    /// The running bridge's camera self-check report.
    async fn camera(&self, deadline: Instant) -> crate::Result<Value>;
}

impl Device for Adb {
    async fn ready(&mut self, serial: Option<&OsStr>) -> crate::Result<()> {
        self.select_ready(serial).await
    }

    async fn installed(&mut self) -> crate::Result<()> {
        self.installed_owner().await.map(drop)
    }

    fn path(&self) -> InstallPath {
        self.owner()
    }

    async fn doctor(&self) -> crate::Result<(bool, String)> {
        self.script("doctor").await
    }

    async fn auth_mode(&self) -> &'static str {
        crate::setup::installed_auth_mode(self).await
    }

    async fn camera(&self, deadline: Instant) -> crate::Result<Value> {
        camera::read(self, deadline).await
    }
}

struct Report {
    verdicts: [Option<Verdict>; 8],
    auth_mode: &'static str,
    owner: InstallPath,
    /// The camera check's fix, measured line and kept report fields.
    camera: (Option<&'static str>, Option<String>, Option<Value>),
}

impl Report {
    fn new() -> Self {
        Self {
            verdicts: [None; 8],
            auth_mode: "unavailable",
            owner: InstallPath::Legacy,
            camera: (None, None, None),
        }
    }
}

/// Observe eight checks with a bounded transport; never repair device state.
pub async fn execute(options: &Options) -> Value {
    let mut report = Report::new();
    let stop = match Adb::discover(options.adb.as_deref()) {
        Ok(mut adb) => {
            report.verdicts[0] = Some(Verdict::Passed);
            let deadline = Instant::now() + Duration::from_secs(options.timeout_seconds);
            observe(&mut adb, options.serial.as_deref(), deadline, &mut report)
                .await
                .err()
        }
        Err(failure) => Some(Stop::Failed(failure)),
    };
    render(&report, stop.as_ref())
}

/// Checks left without a verdict share the reason observation stopped.
fn render(report: &Report, stop: Option<&Stop>) -> Value {
    let unobserved = match stop {
        Some(Stop::TimedOut) => Verdict::TimedOut,
        _ => Verdict::Failed,
    };
    let checks: Vec<_> = CHECKS
        .iter()
        .zip(report.verdicts)
        .enumerate()
        .map(|(index, ((name, fix), verdict))| {
            let observed = verdict.is_some();
            let verdict = verdict.unwrap_or(unobserved);
            let (own_fix, detail, fields) = match index {
                CAMERA if observed => report.camera.clone(),
                _ => (None, None, None),
            };
            let fix = match verdict {
                Verdict::Passed => None,
                Verdict::TimedOut => Some(TIMED_OUT),
                Verdict::Failed if *name == "hassmic" && report.owner == InstallPath::A2 => {
                    Some("Check the A2 device role and its local Wyoming socket.")
                }
                Verdict::Warned | Verdict::Failed => own_fix.or(Some(*fix)),
            };
            let ok = matches!(verdict, Verdict::Passed | Verdict::Warned);
            let mut check = json!({"name":name, "ok":ok, "fix":fix});
            if verdict == Verdict::TimedOut {
                check["timed_out"] = Value::Bool(true);
            }
            if verdict == Verdict::Warned {
                check["warned"] = Value::Bool(true);
            }
            if let Some(detail) = detail {
                check["detail"] = Value::String(detail);
            }
            if let Some(fields) = fields {
                check["report"] = fields;
            }
            check
        })
        .collect();
    let ok = checks.iter().all(|check| check["ok"] == true);
    json!({"type":"result", "command":"doctor", "ok":ok, "checks":checks, "auth_mode":report.auth_mode})
}

async fn observe(
    device: &mut impl Device,
    serial: Option<&OsStr>,
    deadline: Instant,
    report: &mut Report,
) -> Result<(), Stop> {
    bounded(deadline, device.ready(serial)).await?;
    report.verdicts[1] = Some(Verdict::Passed);
    let installed = bounded(deadline, device.installed()).await;
    report.owner = device.path();
    installed?;
    let (probes, mode) = verdicts(device, deadline).await?;
    for (slot, verdict) in report.verdicts[2..CAMERA].iter_mut().zip(probes) {
        *slot = Some(verdict);
    }
    report.auth_mode = mode;
    // A camera that cannot be reached fails its own check only.
    let step = deadline.min(Instant::now() + STEP_LIMIT);
    let read = match bounded(deadline, device.camera(step)).await {
        Ok(read) => Ok(read),
        Err(Stop::Failed(failure)) => Err(failure),
        Err(Stop::TimedOut) => return Err(Stop::TimedOut),
    };
    let (verdict, fix, detail) = camera::judge(read.as_ref());
    report.verdicts[CAMERA] = Some(verdict);
    report.camera = (fix, detail, read.ok().as_ref().map(camera::fields));
    Ok(())
}

/// One round trip, within both its own limit and the whole run's deadline.
async fn bounded<T>(deadline: Instant, work: impl Future<Output = crate::Result<T>>) -> Result<T, Stop> {
    let limit = deadline.saturating_duration_since(Instant::now()).min(STEP_LIMIT);
    match tokio::time::timeout(limit, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(failure)) => Err(Stop::Failed(failure)),
        Err(_) => Err(Stop::TimedOut),
    }
}

async fn verdicts(device: &impl Device, deadline: Instant) -> Result<([Verdict; 5], &'static str), Stop> {
    let (success, output) = bounded(deadline, device.doctor()).await?;
    let checks = if success {
        probes(&output, host_now()).unwrap_or([Verdict::Failed; 5])
    } else {
        [Verdict::Failed; 5]
    };
    let mode = bounded(deadline, async { Ok(device.auth_mode().await) })
        .await
        .unwrap_or("unavailable");
    Ok((checks, mode))
}

pub(crate) async fn selected(adb: &Adb) -> crate::Result<([bool; 5], &'static str)> {
    match verdicts(adb, Instant::now() + 2 * STEP_LIMIT).await {
        Ok((checks, mode)) => Ok((checks.map(|verdict| verdict == Verdict::Passed), mode)),
        Err(Stop::Failed(failure)) => Err(failure),
        Err(Stop::TimedOut) => Err(Failure("doctor_timeout")),
    }
}

#[allow(clippy::disallowed_methods, reason = "Existing host time")]
fn host_now() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs())
}

fn probes(output: &str, now: Option<u64>) -> Option<[Verdict; 5]> {
    let mut values = std::collections::BTreeMap::new();
    for line in output.lines() {
        let (key, value) = line.split_once('=')?;
        if !["hassmic", "egress", "clock", "disk_free", "process_user"].contains(&key)
            || values.insert(key, value).is_some()
        {
            return None;
        }
    }
    if values.len() != 5 {
        return None;
    }
    let pass = |ok: bool| if ok { Verdict::Passed } else { Verdict::Failed };
    Some([
        pass(values["hassmic"] == "ok"),
        // A device that ran out of time for its egress connect says so.
        match values["egress"] {
            "ok" => Verdict::Passed,
            "timeout" => Verdict::TimedOut,
            _ => Verdict::Failed,
        },
        pass(
            values["clock"]
                .parse::<u64>()
                .ok()
                .zip(now)
                .is_some_and(|(device, host)| device.abs_diff(host) <= 300),
        ),
        pass(values["disk_free"].parse::<u64>().is_ok_and(|kb| kb >= 256 * 1024)),
        pass(matches!(values["process_user"], "nobody" | "9999")),
    ])
}

pub(crate) fn summary(checks: [bool; 5]) -> String {
    let failed: Vec<_> = CHECKS[2..CAMERA]
        .iter()
        .zip(checks)
        .filter_map(|((name, _), ok)| (!ok).then_some(*name))
        .collect();
    let mut summary = format!("Doctor: {}/5 device checks passed.", checks.len() - failed.len());
    if !failed.is_empty() {
        summary.push_str(" Failed: ");
        summary.push_str(&failed.join(", "));
        summary.push('.');
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;

    const HEALTHY: &str = "hassmic=ok\negress=ok\nclock={now}\ndisk_free=262144\nprocess_user=nobody\n";

    /// A healthy A2 Echo whose every round trip takes `delay`; `hang` never answers.
    struct Slow {
        delay: Duration,
        hang: Option<&'static str>,
        doctor: String,
        camera: crate::Result<Value>,
    }

    impl Slow {
        fn new(delay: u64) -> Self {
            let now = host_now().unwrap_or_default().to_string();
            Self {
                delay: Duration::from_secs(delay),
                hang: None,
                doctor: HEALTHY.replace("{now}", &now),
                camera: Ok(camera("ok", "open")),
            }
        }

        async fn answer(&self, step: &str) {
            if self.hang == Some(step) {
                pending::<()>().await;
            }
            tokio::time::sleep(self.delay).await;
        }
    }

    impl Device for Slow {
        async fn ready(&mut self, _: Option<&OsStr>) -> crate::Result<()> {
            self.answer("ready").await;
            Ok(())
        }
        async fn installed(&mut self) -> crate::Result<()> {
            self.answer("installed").await;
            Ok(())
        }
        fn path(&self) -> InstallPath {
            InstallPath::A2
        }
        async fn doctor(&self) -> crate::Result<(bool, String)> {
            self.answer("doctor").await;
            Ok((true, self.doctor.clone()))
        }
        async fn auth_mode(&self) -> &'static str {
            self.answer("auth_mode").await;
            "chatgpt"
        }
        async fn camera(&self, _: Instant) -> crate::Result<Value> {
            self.answer("camera").await;
            self.camera.clone()
        }
    }

    /// The bridge's report for a still and stream that worked, or a closed shutter.
    fn camera(verdict: &str, shutter: &str) -> Value {
        json!({"version":1,"verdict":verdict,"reason":null,"shutter":shutter,"camera":null,
            "still":{"code":"OK","width":1440,"height":1080,"jpeg_bytes":120_000,"ms":2200},
            "stream":{"code":"OK","frames":2,"width":640,"height":480,"first_frame_ms":900}})
    }

    async fn run(mut device: Slow, total: u64) -> (Value, Duration) {
        let start = Instant::now();
        let mut report = Report::new();
        report.verdicts[0] = Some(Verdict::Passed);
        let stop = observe(&mut device, None, start + Duration::from_secs(total), &mut report)
            .await
            .err();
        (render(&report, stop.as_ref()), start.elapsed())
    }

    fn states(result: &Value) -> Vec<&str> {
        let checks = result["checks"].as_array().map_or(&[][..], Vec::as_slice);
        checks
            .iter()
            .map(|check| match (&check["ok"], &check["timed_out"], &check["warned"]) {
                (Value::Bool(true), _, Value::Bool(true)) => "warn",
                (Value::Bool(true), ..) => "ok",
                (_, Value::Bool(true), _) => "timeout",
                _ => "fail",
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_healthy_echo_passes_every_check() {
        // Five 20 s round trips: past the old shared 15 s limit, each within its own.
        let (result, elapsed) = run(Slow::new(20), 300).await;
        assert_eq!(elapsed, Duration::from_secs(100));
        assert_eq!(states(&result), ["ok"; 8]);
        assert_eq!(result["ok"], true);
        assert_eq!(result["auth_mode"], "chatgpt");
        assert_eq!(result["checks"][7]["report"]["still"]["width"], 1440);
        assert_eq!(
            result["checks"][7]["detail"],
            "shutter open; still 1440x1080 120000 B in 2200 ms; stream 2 frames 640x480, first in 900 ms"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_round_trip_that_never_answers_times_out_its_checks_only() {
        let mut device = Slow::new(1);
        device.hang = Some("doctor");
        let (result, elapsed) = run(device, 300).await;
        assert_eq!(elapsed, Duration::from_secs(2) + STEP_LIMIT);
        assert_eq!(
            states(&result),
            [
                "ok", "ok", "timeout", "timeout", "timeout", "timeout", "timeout", "timeout"
            ]
        );
        assert_eq!(result["ok"], false);
        assert_eq!(result["checks"][2]["fix"], TIMED_OUT);
        assert_eq!(result["auth_mode"], "unavailable");

        // A slow auth read leaves every check standing.
        let mut device = Slow::new(1);
        device.hang = Some("auth_mode");
        let (result, _) = run(device, 300).await;
        assert_eq!(states(&result), ["ok"; 8]);
        assert_eq!(result["auth_mode"], "unavailable");
    }

    #[tokio::test(start_paused = true)]
    async fn the_whole_run_stays_within_timeout_seconds() {
        let (result, elapsed) = run(Slow::new(20), 30).await;
        assert_eq!(elapsed, Duration::from_secs(30));
        assert_eq!(
            states(&result),
            [
                "ok", "ok", "timeout", "timeout", "timeout", "timeout", "timeout", "timeout"
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_echo_still_reports_real_failures_with_their_fixes() {
        let mut device = Slow::new(20);
        device.doctor = device.doctor.replace("disk_free=262144", "disk_free=1");
        device.doctor = device.doctor.replace("hassmic=ok", "hassmic=failed");
        let (result, _) = run(device, 300).await;
        assert_eq!(states(&result), ["ok", "ok", "fail", "ok", "ok", "fail", "ok", "ok"]);
        assert_eq!(
            result["checks"][2]["fix"],
            "Check the A2 device role and its local Wyoming socket."
        );
        assert_eq!(result["checks"][5]["fix"], CHECKS[5].1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_camera_warns_on_a_closed_shutter_and_fails_alone_on_its_own_faults() {
        let mut device = Slow::new(1);
        device.camera = Ok(camera("shuttered", "closed"));
        let (result, _) = run(device, 300).await;
        assert_eq!(states(&result)[7], "warn");
        assert_eq!(result["ok"], true);
        assert!(
            result["checks"][7]["fix"]
                .as_str()
                .is_some_and(|fix| fix.contains("shutter is closed"))
        );

        let mut device = Slow::new(1);
        device.camera = Err(Failure("setup_camera_check_missing"));
        let (result, _) = run(device, 300).await;
        assert_eq!(states(&result), ["ok", "ok", "ok", "ok", "ok", "ok", "ok", "fail"]);
        assert_eq!(result["ok"], false);
        assert!(result["checks"][7].get("report").is_none());

        // The camera round trip has its own step limit.
        let mut device = Slow::new(1);
        device.hang = Some("camera");
        let (result, elapsed) = run(device, 300).await;
        assert_eq!(elapsed, Duration::from_secs(4) + STEP_LIMIT);
        assert_eq!(states(&result)[7], "timeout");
        assert_eq!(result["checks"][7]["fix"], TIMED_OUT);
    }

    #[test]
    fn thresholds_and_untrusted_probe_frames_fail_closed() {
        use Verdict::{Failed as F, Passed as P, TimedOut as T};
        let healthy = "hassmic=ok\negress=ok\nclock=1000\ndisk_free=262144\nprocess_user=9999\n";
        assert_eq!(probes(healthy, Some(1300)), Some([P; 5]));
        assert_eq!(probes(healthy, Some(1301)), Some([P, P, F, P, P]));
        assert_eq!(probes(healthy, None), Some([P, P, F, P, P]));
        assert_eq!(
            probes(&healthy.replace("262144", "262143"), Some(1000)),
            Some([P, P, P, F, P])
        );
        assert_eq!(
            probes(&healthy.replace("egress=ok", "egress=timeout"), Some(1000)),
            Some([P, T, P, P, P])
        );
        for invalid in ["", &format!("{healthy}egress=ok\n"), &format!("{healthy}unknown=ok\n")] {
            assert_eq!(probes(invalid, Some(1000)), None);
        }
    }
}
