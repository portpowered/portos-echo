//! The generation's timer owner. World decides when to wake it and authorizes
//! each delivery, while the inbox owns live and idle admission.
mod condition;
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
#[path = "park/park_tests.rs"]
mod park_tests;
#[cfg(test)]
pub(crate) use loop_tests::{fixture_run as with_loop_fixture, poll_fixture as poll_loop_fixture};
mod management;
#[path = "presence/mod.rs"]
mod presence;
mod session_loop;
#[cfg(test)]
pub(crate) use session_loop::TICK_ASK;
mod session_watch;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{fixture_at as timer_fixture_at, quiet_timer_fixture};
#[cfg(test)]
#[path = "cron/tests/delivery.rs"]
mod delivery_tests;
mod timer_delivery;
mod timer_tool;
#[cfg(test)]
mod watch_tests;

pub(crate) use management::{NAMES, runner_specs};
pub(crate) mod reminders;

use super::{PendingWake, Wake, WakeInbox, WakeMode, WakeOrigin};
use crate::{
    bridge_trace::Trace,
    bridge_wake::admission::{RemoteEnd, Voice},
    bridge_world::Controller,
};
use echo_config::BridgeConfig;
use echo_core_api::{TimersCommand, TimersEvent};
use echo_svc_cron::{Claimed, Cron, CronError, Due, FileStore, Limits, Scope};
use futures_util::{StreamExt as _, stream::FuturesUnordered};
use jiff::{Timestamp, tz::TimeZone};
use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    path::Path,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, SystemTime},
};
use tokio::{sync::watch, time::Instant};

#[derive(Clone)]
pub(crate) struct Timers(Arc<State>);

struct State {
    entries: Mutex<Result<Schedule, CronError>>,
    screen: watch::Sender<ScreenWakes>,
    trace: Trace,
    zone: TimeZone,
    loop_max: Duration,
    park_max: Duration,
    voice: OnceLock<Voice>,
    conditions: condition::Conditions,
    presence_camera: Option<crate::bridge_camera::stream::FrameBus>,
    wakes: echo_config::WakesConfig,
    /// Captured when the owner starts, so tool tasks use the same fake clock.
    clock: Option<(SystemTime, Instant)>,
}

struct Schedule {
    cron: Cron<FileStore>,
    deferred_due: Option<Claimed>,
    // An active delivery has no settlement decision until the inbox replies.
    claimed_timers: BTreeMap<super::WakeId, Option<timer_delivery::PendingSettlement>>,
    loops: BTreeMap<super::WakeId, session_loop::Loop>,
    watches: BTreeMap<super::WakeId, session_watch::Watch>,
    pending: VecDeque<(PendingWake, RemoteEnd)>,
    watch_deliveries: Option<(RemoteEnd, usize)>,
    presence: Option<presence::Motion>,
}

tokio::task_local! { static CURRENT: Timers; }

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ScreenTimer {
    pub(crate) id: super::WakeId,
    pub(crate) label: String,
    pub(crate) ends_at_ms: i64,
}

#[derive(PartialEq, Eq)]
pub(crate) struct ScreenWakes {
    pub(crate) timers: Vec<ScreenTimer>,
    watched: Vec<super::WakeId>,
    camera_covered: bool,
}

impl Schedule {
    fn screen_wakes(&self) -> ScreenWakes {
        ScreenWakes {
            timers: self.screen_timers(),
            watched: self.watches.keys().cloned().collect(),
            camera_covered: self.presence.as_ref().is_some_and(|motion| motion.covered),
        }
    }

    fn screen_timers(&self) -> Vec<ScreenTimer> {
        let mut timers: Vec<_> = self
            .cron
            .list()
            .into_iter()
            .filter(|entry| matches!(entry.kind, "timer" | "loop"))
            .map(|entry| ScreenTimer {
                id: entry.id,
                label: entry.label.unwrap_or_default(),
                ends_at_ms: entry.next.as_millisecond(),
            })
            .chain(self.loops.values().filter_map(session_loop::Loop::screen_final_tick))
            .collect();
        timers.sort_unstable_by(|left, right| left.id.0.cmp(&right.id.0));
        timers
    }
}

impl Timers {
    pub(crate) fn configured(
        config: &BridgeConfig,
        trace: &Trace,
        cloud: Option<crate::bridge_cloud::Cloud>,
        camera: Option<&crate::bridge_camera::OwnCamera>,
    ) -> Option<Self> {
        let private = crate::bridge_state::private_dir()?;
        let limits = Limits {
            max_durable: config.wakes.max_durable,
            max_session: config.wakes.max_session,
            min_period: Duration::from_secs(u64::from(config.wakes.min_period_seconds)),
            missed_grace: Duration::from_secs(u64::from(config.wakes.missed_grace_seconds)),
        };
        let zone = config
            .codex
            .time_zone
            .as_deref()
            .and_then(|name| TimeZone::get(name).ok());
        let clock = crate::bridge_time::SIM_TIME.try_with(|anchor| *anchor).ok().flatten();
        let mut timers = Self::open(
            &private,
            trace,
            limits,
            zone.unwrap_or_else(TimeZone::system),
            clock,
            Duration::from_secs(u64::from(config.wakes.loop_max_minutes) * 60),
            condition::Conditions::configured(config, cloud),
        );
        let state = Arc::get_mut(&mut timers.0)?;
        state.park_max = Duration::from_secs(u64::from(config.wakes.park_max_minutes) * 60);
        let fixture = crate::bridge_camera::presence_fixture::CAMERA.try_with(Arc::clone).ok();
        let synthetic = fixture.map(crate::bridge_camera::presence_fixture::FakeCamera::own);
        state.presence_camera = synthetic.as_ref().or(camera).and_then(presence::bus);
        state.wakes = config.wakes;
        Some(timers)
    }

    fn open(
        private: &Path,
        trace: &Trace,
        limits: Limits,
        zone: TimeZone,
        clock: Option<(SystemTime, Instant)>,
        loop_max: Duration,
        conditions: condition::Conditions,
    ) -> Self {
        let entries = timestamp(clock).map(|now| {
            let (cron, missed) = Cron::load(FileStore::new(private), limits, now);
            record_missed(trace.clone(), missed);
            Schedule {
                cron,
                deferred_due: None,
                claimed_timers: BTreeMap::new(),
                loops: BTreeMap::new(),
                watches: BTreeMap::new(),
                pending: VecDeque::new(),
                watch_deliveries: None,
                presence: None,
            }
        });
        let screen = entries.as_ref().map_or_else(
            |_| ScreenWakes {
                timers: Vec::new(),
                watched: Vec::new(),
                camera_covered: false,
            },
            Schedule::screen_wakes,
        );
        Self(Arc::new(State {
            entries: Mutex::new(entries),
            screen: watch::channel(screen).0,
            trace: trace.clone(),
            zone,
            clock,
            loop_max,
            park_max: Duration::from_secs(u64::from(echo_config::WakesConfig::default().park_max_minutes) * 60),
            conditions,
            presence_camera: None,
            wakes: echo_config::WakesConfig::default(),
            voice: OnceLock::new(),
        }))
    }

    fn world(&self) -> Arc<Controller> {
        self.0.trace.world()
    }

    pub(crate) fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).ok()
    }

    pub(crate) fn screen_wakes(&self) -> watch::Receiver<ScreenWakes> {
        self.0.screen.subscribe()
    }

    pub(crate) fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn stop_from_screen(&self, id: &super::WakeId) -> bool {
        if let Some(run) = id.0.strip_prefix("park-") {
            return self.0.voice.get().is_some_and(|voice| voice.cancel_park(run));
        }
        self.modify(|schedule, _, now| {
            self.retire_loops(schedule, now);
            if let Some(entry) = schedule.loops.get(id) {
                if entry.condition_fired() {
                    return Ok(false);
                }
                self.retire_loop(schedule, id, session_loop::StopReason::Screen);
                return Ok(true);
            }
            if schedule
                .cron
                .list()
                .iter()
                .any(|entry| &entry.id == id && entry.kind == "timer")
            {
                schedule.cron.try_cancel(id, None)
            } else {
                Ok(false)
            }
        })
        .unwrap_or_default()
    }

    fn change<T>(
        &self,
        operation: impl FnOnce(&mut Cron<FileStore>, Timestamp) -> Result<T, CronError>,
    ) -> Result<T, CronError> {
        self.modify(|schedule, now, _| operation(&mut schedule.cron, now))
    }

    fn modify<T>(
        &self,
        operation: impl FnOnce(&mut Schedule, Timestamp, Instant) -> Result<T, CronError>,
    ) -> Result<T, CronError> {
        let mut entries = self.0.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let schedule = entries.as_mut().map_err(|error| error.clone())?;
        schedule.cron.check_loaded()?;
        let now = timestamp(self.0.clock)?;
        let instant = Instant::now();
        let result = operation(schedule, now, instant);
        let due = schedule
            .deferred_due
            .as_ref()
            .map(|_| now)
            .or_else(|| schedule.cron.next_due());
        let deadline = due.and_then(|due| {
            let wait = if due > now {
                due.duration_since(now).unsigned_abs()
            } else {
                Duration::ZERO
            };
            let wait = if result.as_ref().err() == Some(&CronError::Store) {
                wait.max(Duration::from_secs(1))
            } else {
                wait
            };
            instant.checked_add(wait)
        });
        let presence = self.presence_deadline(schedule, instant);
        let deadline = deadline
            .into_iter()
            .chain(presence)
            .chain(
                schedule
                    .claimed_timers
                    .values()
                    .flatten()
                    .map(|pending| pending.retry_at),
            )
            .chain(schedule.loops.values().map(|entry| entry.cap))
            .chain(
                schedule
                    .loops
                    .values()
                    .filter_map(session_loop::Loop::condition_deadline),
            )
            .chain(schedule.watches.values().filter_map(|watch| watch.condition.deadline()))
            .min();
        self.world().set_timer_deadline(deadline);
        let projected = schedule.screen_wakes();
        self.0.screen.send_if_modified(|current| {
            if *current == projected {
                return false;
            }
            *current = projected;
            true
        });
        result
    }

    #[cfg(test)]
    fn due(&self) -> Vec<Due> {
        let (due, missed) = self.change(Cron::try_take_due).unwrap();
        record_missed(self.0.trace.clone(), missed);
        due
    }

    #[cfg(test)]
    fn end_session(&self) {
        if self.world().timer_event(TimersEvent::SessionEnded) == Some(TimersCommand::CancelSession) {
            let _ = self.change(|cron, _| Ok(cron.cancel_session()));
        }
    }

    fn wake(&self, due: Due) -> Option<Wake> {
        let world = self.world();
        let command = world.timer_event(TimersEvent::Due {
            id: &due.id,
            session: due.scope == Scope::Session,
        });
        if command != Some(TimersCommand::DeliverWake { id: due.id.clone() }) {
            return None;
        }
        Some(Wake {
            origin: origin(due.kind),
            text: super::text::scheduled_text(&due, due.zone.as_ref().unwrap_or(&self.0.zone)),
            params: super::text::wake_params(due.params, None),
            speak: due.arm.speak,
            mode: WakeMode::InjectOrStart,
            loop_id: due.loop_id,
        })
    }

    async fn run(&self, voice: &Voice) {
        let (_lease, receiver) = watch::channel(());
        let inbox = WakeInbox::new(voice.clone(), receiver, Some(&self.0.trace));
        let mut ends = voice.terminal();
        let world = self.world();
        if self.change(|_, _| Ok(())).is_err() {
            self.record_store_failed("load");
        }
        let mut deliveries = FuturesUnordered::new();
        let mut scoped = FuturesUnordered::new();
        let mut readings = FuturesUnordered::new();
        let expiry = voice.park_expired();
        tokio::pin!(expiry);
        loop {
            tokio::select! {
                biased;
                owner = expiry.as_mut() => {
                    voice.finish_park_cap(&owner);
                    expiry.set(voice.park_expired());
                }
                ended = ends.recv() => match ended {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let _ = self.modify(|schedule, _, now| {
                            self.retire_loops(schedule, now);
                            self.retire_watches(schedule);
                            Ok(())
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
                () = world.timer_due.notified() => {
                    for claim in self.poll(voice) {
                        deliveries.push(self.deliver(&inbox, claim));
                    }
                    readings.extend(self.start_conditions());
                }
                Some(reading) = readings.next() => {
                    if let Some((id, reading)) = reading {
                        self.condition_read(voice, &id, reading);
                    }
                }
                Some(()) = deliveries.next() => {}
                Some(owner) = scoped.next() => self.watch_delivered(&owner),
            }
            // A scoped wake owns the opening attempt until it settles. Later
            // results can then enter that call through its turn queue.
            if scoped.is_empty()
                && let Some((wake, owner)) = self.take_parked_wake()
            {
                let inbox = &inbox;
                scoped.push(async move {
                    let _ = inbox.post_scoped(wake, &owner).await;
                    owner
                });
            }
            self.finish_empty_park(voice);
        }
    }
}

fn timestamp(clock: Option<(SystemTime, Instant)>) -> Result<Timestamp, CronError> {
    let time = clock.map_or_else(crate::bridge_time::now, |(epoch, start)| {
        epoch.checked_add(start.elapsed()).unwrap_or(epoch)
    });
    Timestamp::try_from(time).map_err(|_| CronError::Store)
}

fn record_missed(mut trace: Trace, missed: Vec<echo_svc_cron::Missed>) {
    for missed in missed {
        let _ = trace.record(
            "wake.missed",
            None,
            serde_json::json!({
                "id":missed.id.0, "origin":origin(missed.kind).name(), "late_seconds":missed.late_seconds,
            }),
        );
    }
}

fn origin(kind: &str) -> WakeOrigin {
    match kind {
        "schedule" => WakeOrigin::Schedule,
        "loop" => WakeOrigin::Loop,
        _ => WakeOrigin::Timer,
    }
}

pub(crate) async fn scope<T>(timers: Option<(Timers, &Voice)>, work: impl Future<Output = T>) -> T {
    let Some((timers, voice)) = timers else {
        return work.await;
    };
    let _reminders = crate::bridge_wake::admission::reminder_owner::bind(&timers);
    let _ = timers.0.voice.set(voice.clone());
    let output = CURRENT
        .scope(timers.clone(), async {
            tokio::select! {
                output = work => output,
                () = timers.run(voice) => std::future::pending().await,
            }
        })
        .await;
    timers.shutdown_session_wakes();
    timers.world().set_timer_deadline(None);
    output
}

pub(super) fn local_time(at: Timestamp, zone: &TimeZone) -> String {
    let local = at.to_zoned(zone.clone());
    format!("{}, {}", local.strftime("%H:%M %a"), zone.iana_name().unwrap_or("UTC"))
}
