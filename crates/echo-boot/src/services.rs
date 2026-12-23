use std::{net::IpAddr, time::Duration};

use crate::{Digest, HostOps, Log, Result, Slot};

const SAMPLE: Duration = Duration::from_secs(1);
const NETWORK_SETTLE: Duration = Duration::from_secs(5);
const INITIAL_LIMIT: Duration = Duration::from_secs(10);
/// The `clock sync` command's own bound on its measurement, name lookups included (`BOUND` in echo-bridge-voice's
/// `bridge_time/clock_command.rs`).
const SNTP_BOUND: Duration = Duration::from_secs(5);
/// 40 s. The clock job is a fresh exec of the release that builds a runtime, resolves the servers and measures
/// under [`SNTP_BOUND`]. At cold boot on the slowest board the exec alone can take most of [`crate::COLD_EXEC`];
/// a 6 s limit could not cover it, and each miss then waited the whole period.
const CLOCK_LIMIT: Duration = crate::COLD_EXEC
    .saturating_add(SNTP_BOUND)
    .saturating_add(Duration::from_secs(5));
const CLOCK_PERIOD: Duration = Duration::from_hours(6);
/// A failed or timed-out sync is retried after this, doubling up to [`CLOCK_RETRY_MAX`]; only a success waits
/// [`CLOCK_PERIOD`]. Android's own NTP is blocked by the firewall, so this job alone sets the time.
const CLOCK_RETRY: Duration = Duration::from_secs(30);
const CLOCK_RETRY_MAX: Duration = Duration::from_mins(30);

pub enum ClockStatus {
    Running,
    Adjusted,
    Unchanged,
}

/// Reconciles the selected package while keeping an existing screen usable after a failed refresh.
///
/// # Errors
/// Reports an unavailable package, failed refresh or failed launch.
pub fn reconcile_screen(
    installed: Option<impl FnOnce() -> Result<Digest>>,
    selected: Result<Option<Digest>>,
    install: impl FnOnce(&Digest) -> Result<()>,
    launch: impl FnOnce() -> Result<()>,
    mut log: impl FnMut(&'static str),
) -> Result<()> {
    let available = installed.is_some();
    let reconcile = selected.and_then(|digest| match digest {
        Some(wanted) => {
            let actual = installed.map(|read| read()).transpose()?;
            if actual.as_ref() == Some(&wanted) {
                Ok(())
            } else {
                install(&wanted)
            }
        }
        None if !available => Err("screen APK unavailable"),
        _ => Ok(()),
    });
    match reconcile {
        Ok(()) => launch(),
        Err(error) => {
            if available && let Err(stage) = launch() {
                log(stage);
            }
            Err(error)
        }
    }
}

#[derive(Default)]
pub(super) struct Services {
    prepared: Option<Slot>,
    initial_deadline: Option<Duration>,
    core_admitted: bool,
    sample_at: Duration,
    resolvers: Vec<IpAddr>,
    settle_at: Duration,
    clock: ClockSchedule,
}

impl Services {
    pub(super) fn tick(&mut self, host: &mut impl HostOps, slot: Slot) -> bool {
        let now = host.now();
        self.device(host, slot);
        let first = self.initial_deadline.is_none();
        let deadline = *self.initial_deadline.get_or_insert(now + INITIAL_LIMIT);
        if now >= self.sample_at {
            self.sample_at = now + SAMPLE;
            self.sample_network(host, now, first);
        }
        let online = !self.resolvers.is_empty() && now >= self.settle_at;
        self.core_admitted |= online || now >= deadline;
        self.clock.step(&mut HostClock(host), now, online);
        self.core_admitted
    }

    fn device(&mut self, host: &mut impl HostOps, slot: Slot) {
        match host.poll_device() {
            Ok(true) if self.prepared != Some(slot) => {
                let first = self.prepared.replace(slot).is_none();
                report(host, |host| host.prepare_device(slot, first));
            }
            Ok(_) => (),
            Err(stage) => host.log(Log::DeviceService(stage)),
        }
    }

    fn sample_network(&mut self, host: &mut impl HostOps, now: Duration, first: bool) {
        let mut resolvers = host.network().unwrap_or_else(|stage| {
            host.log(Log::DeviceService(stage));
            Vec::new()
        });
        resolvers.sort_unstable();
        resolvers.dedup();
        if resolvers != self.resolvers {
            self.settle_at = if first { now } else { now + NETWORK_SETTLE };
            self.resolvers = resolvers;
            host.log(Log::Network(!self.resolvers.is_empty()));
        }
    }

    pub(super) fn stop(&mut self, host: &mut impl HostOps) -> Result<()> {
        let [clock, device] = [host.stop_clock(), host.stop_device()];
        clock.and(device)?;
        self.clock.started = None;
        self.prepared = None;
        self.sample_at = Duration::ZERO;
        self.resolvers.clear();
        Ok(())
    }
}

/// The clock job's effects, narrowed from [`HostOps`] so its schedule is tested alone.
trait ClockJob {
    fn start(&mut self) -> Result<()>;
    fn poll(&mut self) -> Result<ClockStatus>;
    fn stop(&mut self) -> Result<()>;
    fn write_rtc(&mut self) -> Result<()>;
    fn log(&mut self, stage: &'static str);
}

struct HostClock<'a, H>(&'a mut H);

impl<H: HostOps> ClockJob for HostClock<'_, H> {
    fn start(&mut self) -> Result<()> {
        self.0.start_clock()
    }

    fn poll(&mut self) -> Result<ClockStatus> {
        self.0.poll_clock()
    }

    fn stop(&mut self) -> Result<()> {
        self.0.stop_clock()
    }

    fn write_rtc(&mut self) -> Result<()> {
        self.0.write_rtc()
    }

    fn log(&mut self, stage: &'static str) {
        self.0.log(Log::DeviceService(stage));
    }
}

/// When the clock job runs: after network admission, again [`CLOCK_PERIOD`] after a success, and with backoff
/// after a failure. A sync that loses the network runs again as soon as it is back.
#[derive(Default)]
struct ClockSchedule {
    started: Option<Duration>,
    due: Duration,
    retry: Option<Duration>,
}

impl ClockSchedule {
    fn step(&mut self, job: &mut impl ClockJob, now: Duration, online: bool) {
        let Some(started) = self.started else {
            if online && now >= self.due {
                match job.start() {
                    Ok(()) => self.started = Some(now),
                    Err(stage) => {
                        job.log(stage);
                        self.failed(now);
                    }
                }
            }
            return;
        };
        if !online {
            job.log("clock sync lost network");
            stop_job(job);
            self.started = None;
            self.due = now;
            return;
        }
        if now >= started + CLOCK_LIMIT {
            job.log("clock sync timed out");
            stop_job(job);
            self.failed(now);
            return;
        }
        match job.poll() {
            Ok(ClockStatus::Running) => (),
            Ok(status) => {
                self.started = None;
                self.retry = None;
                self.due = started + CLOCK_PERIOD;
                if matches!(status, ClockStatus::Adjusted)
                    && let Err(stage) = job.write_rtc()
                {
                    job.log(stage);
                }
            }
            Err(stage) => {
                job.log(stage);
                stop_job(job);
                self.failed(now);
            }
        }
    }

    fn failed(&mut self, now: Duration) {
        let delay = self
            .retry
            .map_or(CLOCK_RETRY, |last| last.saturating_mul(2).min(CLOCK_RETRY_MAX));
        self.started = None;
        self.retry = Some(delay);
        self.due = now + delay;
    }
}

fn stop_job(job: &mut impl ClockJob) {
    if let Err(stage) = job.stop() {
        job.log(stage);
    }
}

fn report<H: HostOps>(host: &mut H, operation: impl FnOnce(&mut H) -> Result<()>) {
    if let Err(stage) = operation(host) {
        host.log(Log::DeviceService(stage));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    enum Step {
        Refuse,
        Stall,
        Finish(Result<ClockStatus>),
    }

    /// A clock job whose starts take the next scripted step; an empty script stalls.
    #[derive(Default)]
    struct Job {
        script: VecDeque<Step>,
        current: Option<Step>,
        now: u64,
        starts: Vec<u64>,
        stops: Vec<u64>,
        rtc: Vec<u64>,
        logs: Vec<&'static str>,
    }

    impl ClockJob for Job {
        fn start(&mut self) -> Result<()> {
            match self.script.pop_front().unwrap_or(Step::Stall) {
                Step::Refuse => Err("start clock sync"),
                step => {
                    self.starts.push(self.now);
                    self.current = Some(step);
                    Ok(())
                }
            }
        }

        fn poll(&mut self) -> Result<ClockStatus> {
            match self.current.take() {
                Some(Step::Finish(result)) => result,
                step => {
                    self.current = step;
                    Ok(ClockStatus::Running)
                }
            }
        }

        fn stop(&mut self) -> Result<()> {
            self.current = None;
            self.stops.push(self.now);
            Ok(())
        }

        fn write_rtc(&mut self) -> Result<()> {
            self.rtc.push(self.now);
            Ok(())
        }

        fn log(&mut self, stage: &'static str) {
            self.logs.push(stage);
        }
    }

    /// Steps the schedule once a second of a fake clock, through `until` seconds.
    fn run(script: Vec<Step>, until: u64, online: impl Fn(u64) -> bool) -> Job {
        let mut job = Job {
            script: script.into(),
            ..Job::default()
        };
        let mut schedule = ClockSchedule::default();
        for second in 0..=until {
            job.now = second;
            schedule.step(&mut job, Duration::from_secs(second), online(second));
        }
        job
    }

    #[test]
    fn a_failed_clock_sync_retries_with_backoff_and_only_a_success_waits_six_hours() {
        let mut script: Vec<Step> = (0..8).map(|_| Step::Stall).collect();
        script.extend([
            Step::Finish(Ok(ClockStatus::Unchanged)),
            Step::Finish(Err("clock sync failed")),
            Step::Finish(Ok(ClockStatus::Adjusted)),
        ]);
        let job = run(script, 49_041, |_| true);
        // Each stalled try is stopped 40 s in, and the next starts 30 s, 1, 2, 4, 8, 16 and then 30 min later.
        // The success at 5810 s waits 6 h; the failure after it starts the backoff again at 30 s.
        assert_eq!(
            job.starts,
            [0, 70, 170, 330, 610, 1130, 2130, 3970, 5810, 27_410, 27_441, 49_041]
        );
        assert_eq!(job.stops, [40, 110, 210, 370, 650, 1170, 2170, 4010, 27_411]);
        assert_eq!(job.rtc, [27_442]);
        assert_eq!(
            job.logs.iter().filter(|&&line| line == "clock sync timed out").count(),
            8
        );
        assert_eq!(job.logs.last(), Some(&"clock sync failed"));
    }

    #[test]
    fn a_refused_clock_start_retries_and_a_lost_network_syncs_again_when_it_returns() {
        let job = run(vec![Step::Refuse], 153, |second| !(50..=52).contains(&second));
        assert_eq!(job.starts, [30, 53, 153]);
        assert_eq!(job.stops, [50, 93]);
        assert_eq!(
            job.logs,
            ["start clock sync", "clock sync lost network", "clock sync timed out"]
        );
        assert_eq!(job.rtc, Vec::<u64>::new());
    }
}
