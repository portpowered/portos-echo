//! The session controller composes the ordered device, session, pacer, call, delegation, tools,
//! Port OS, timers and trace World.
use echo_core_api::{
    Broken, Clock, Command, Commands, DelegationCommand, DeviceControl, DeviceEvent, DeviceState, DeviceView,
    EntropyUnavailable, Event, Now, OsRng, PendingTrace, Rng, SeededRng, Subsystem, TimersCommand, TimersEvent,
    TraceDrain, TraceFailure, World,
};
use echo_link::LinkConnector;
use echo_sub_device::Device;
use echo_wyoming::{ClientOptions, Endpoint};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

mod call;
mod delegation;
mod pacer;
mod portos;
mod session;
mod slots;
mod tools;
mod voice_reducers;
pub mod witness;
pub use call::CallPort;
pub use delegation::{BudgetPort, DelegationPort, EffectLease, current};
pub use pacer::{PacerPort, scope};
pub use portos::GrantPort;
pub use session::{SessionPort, close_call, open_call};
use slots::Slots;
use voice_reducers::VoiceReducers;
use witness::Witness;

struct BridgeClock {
    start: Instant,
    fixed_epoch: bool,
}

impl Clock for BridgeClock {
    fn now(&self) -> Now {
        Now {
            monotonic: self.start.elapsed(),
            wall: if self.fixed_epoch {
                std::time::UNIX_EPOCH + self.start.elapsed()
            } else {
                crate::bridge_time::now()
            },
        }
    }
}

enum SessionRng {
    Os(OsRng),
    Seeded(SeededRng),
}

impl Rng for SessionRng {
    fn fill(&mut self, dest: &mut [u8]) -> Result<(), EntropyUnavailable> {
        match self {
            Self::Os(rng) => rng.fill(dest),
            Self::Seeded(rng) => rng.fill(dest),
        }
    }
}

type SessionWorld = World<
    Device,
    VoiceReducers,
    echo_sub_portos::Portos,
    echo_sub_timers::Timers,
    echo_sub_trace::Trace,
    BridgeClock,
    SessionRng,
>;

struct State {
    world: SessionWorld,
    delegation_answer: Option<DelegationCommand>,
    runs: Slots<Arc<()>>,
    tools: tools::ToolSlots,
    trace_held: bool,
}

pub struct Controller {
    state: Mutex<State>,
    pub tick_needed: Notify,
    pub timer_due: Notify,
    loop_hold_changed: watch::Sender<()>,
    park_changed: watch::Sender<()>,
    witness: Option<Witness>,
    // Written under the World lock and retained for the life of the controller.
    first_violation: OnceLock<Broken>,
    #[cfg(any(test, feature = "fake"))]
    check_on_drop: bool,
}

impl Controller {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Self::with_witness(None)
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn for_voice_fixture() -> Arc<Self> {
        let mut fixture = Self::with_pacer(None, echo_sub_pacer::State::new(false));
        // A fresh World has no other owner yet.
        if let Some(world) = Arc::get_mut(&mut fixture) {
            world.check_on_drop = true;
        }
        fixture
    }

    /// A fresh World on the fixed epoch and seed, as a witness run has.
    #[cfg(test)]
    fn seeded(seed: u64) -> Arc<Self> {
        let world = Self::with_witness(None);
        {
            let mut state = world.state();
            state.world.clock.fixed_epoch = true;
            state.world.rng = SessionRng::Seeded(SeededRng::new(seed));
        }
        world
    }

    fn with_witness(witness: Option<Witness>) -> Arc<Self> {
        Self::with_pacer(witness, echo_sub_pacer::State::default())
    }

    fn with_pacer(witness: Option<Witness>, pacer: echo_sub_pacer::State) -> Arc<Self> {
        let seed = witness.as_ref().and_then(|witness| witness.seed);
        let start = Instant::now();
        Arc::new(Self {
            state: Mutex::new(State {
                world: World {
                    device: DeviceState::default(),
                    pacer: voice_reducers::State {
                        playback: pacer,
                        session: echo_sub_session::State::new(start.into_std()),
                        call: echo_sub_call::State::default(),
                        delegation: echo_sub_delegation::State::default(),
                        tools: echo_sub_tools::State::default(),
                    },
                    portos: echo_sub_portos::State::default(),
                    timers: echo_sub_timers::State::default(),
                    trace: echo_sub_trace::State::default(),
                    clock: BridgeClock {
                        start,
                        fixed_epoch: seed.is_some(),
                    },
                    rng: seed.map_or(SessionRng::Os(OsRng), |seed| SessionRng::Seeded(SeededRng::new(seed))),
                },
                delegation_answer: None,
                runs: Slots::new(1),
                tools: tools::ToolSlots::new(),
                trace_held: false,
            }),
            tick_needed: Notify::new(),
            timer_due: Notify::new(),
            loop_hold_changed: watch::channel(()).0,
            park_changed: watch::channel(()).0,
            witness,
            first_violation: OnceLock::new(),
            #[cfg(any(test, feature = "fake"))]
            check_on_drop: false,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check_step(&self, state: &mut State) {
        if checks_enabled(cfg!(debug_assertions), self.witness.is_some())
            && let Err(broken) = state.world.check()
        {
            let _ = self.first_violation.set(broken);
        }
    }

    pub fn violation(&self) -> Option<Broken> {
        self.first_violation.get().map(|broken| Broken {
            field: broken.field,
            expected: broken.expected,
            actual: broken.actual,
        })
    }

    fn apply(&self, state: &mut State, generation: u64, change: DeviceEvent) -> DeviceView {
        let mut commands = Commands::default();
        state
            .world
            .step(&mut Event::Device { generation, change }, &mut commands);
        self.check_step(state);
        match commands.take() {
            Some(Command::ApplyDeviceView { view, .. }) => view,
            _ => state.world.device.view(generation),
        }
    }

    /// # Errors
    /// `Error::Trace` when the World's state is poisoned or the trace cannot take the row.
    pub fn publish(&self) -> Result<(), crate::Error> {
        self.witness.as_ref().map_or(Ok(()), |witness| {
            let state = self.state();
            let report = witness::report(&state, self.violation().as_ref());
            drop(state);
            witness.publish(&report)
        })
    }

    /// # Errors
    /// `Error::Trace` when the World's state is poisoned or the trace cannot take the row.
    pub fn enqueue(&self, mut pending: PendingTrace, started: Instant) -> Result<bool, crate::Error> {
        let mut state = self.state.lock().map_err(|_| crate::Error::Trace)?;
        pending.row.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let mut event = Event::TraceRow(Some(pending));
        let mut out = Commands::default();
        state.world.step(&mut event, &mut out);
        self.check_step(&mut state);
        if matches!(event, Event::TraceRow(None)) {
            let wake = out.take_trace_wake();
            if wake {
                // Checked writes, including shutdown receipts after a failed
                // fixture, must always be able to release the FIFO.
                state.trace_held = false;
            }
            Ok(wake)
        } else {
            Err(crate::Error::Trace)
        }
    }

    /// Run the core tick; true when the trace writer has rows to drain.
    pub fn core_tick(&self) -> bool {
        let mut out = Commands::default();
        let mut state = self.state();
        let now = state.world.clock.now().monotonic;
        if state
            .world
            .core_deadline()
            .is_none_or(|due| state.world.timers.view().next_tick(due) > now)
        {
            return false;
        }
        let due = echo_sub_timers::Timers::next_deadline(&state.world.timers);
        state.world.tick(&mut out);
        if due.is_some() && echo_sub_timers::Timers::next_deadline(&state.world.timers).is_none() {
            self.timer_due.notify_one();
        }
        self.check_step(&mut state);
        out.take_trace_wake()
    }

    pub fn set_timer_deadline(&self, deadline: Option<Instant>) {
        let mut state = self.state();
        let start = state.world.clock.start;
        state
            .world
            .timers
            .set_deadline(deadline.map(|deadline| deadline.saturating_duration_since(start)));
        self.tick_needed.notify_one();
    }

    pub fn timer_event(&self, event: TimersEvent<'_>) -> Option<TimersCommand> {
        let mut out = Commands::default();
        let mut state = self.state();
        state.world.step(&mut Event::Timers(event), &mut out);
        self.check_step(&mut state);
        out.take_timer()
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn timer_ticks(&self) -> echo_core_api::TimersView {
        self.state().world.timers.view()
    }

    /// When the core tick runs next: the earliest core deadline, at most once per `CORE_TICK`.
    pub fn core_deadline(&self) -> Option<Instant> {
        let state = self.state();
        let world = &state.world;
        let due = world.timers.view().next_tick(world.core_deadline()?);
        world.clock.start.checked_add(due)
    }

    pub fn close_trace(&self) {
        let mut state = self.state();
        state.trace_held = false;
        state.world.trace.close();
    }

    pub fn hold_trace(&self, held: bool) {
        self.state().trace_held = held;
    }

    pub fn has_witness(&self) -> bool {
        self.witness.is_some()
    }

    pub fn trace_failed(&self) {
        self.trace_outcome(Event::TraceFailed);
    }

    fn trace_outcome(&self, mut event: Event) {
        let mut state = self.state();
        state.world.step(&mut event, &mut Commands::default());
        self.check_step(&mut state);
    }

    /// # Errors
    /// `Error::Trace` when the World's state is poisoned or the trace cannot take the row.
    pub fn current_run(&self) -> Result<Option<String>, crate::Error> {
        Ok(self
            .state
            .lock()
            .map_err(|_| crate::Error::Trace)?
            .world
            .trace
            .current_run())
    }

    /// # Errors
    /// `Error::Trace` when the World's state is poisoned or the trace cannot take the row.
    pub fn set_run(&self, run: Option<&str>) -> Result<(), crate::Error> {
        self.state
            .lock()
            .map_err(|_| crate::Error::Trace)?
            .world
            .trace
            .set_run(run);
        Ok(())
    }
}

const fn checks_enabled(debug: bool, witness: bool) -> bool {
    debug || witness
}

#[cfg(any(test, feature = "fake"))]
impl Drop for Controller {
    fn drop(&mut self) {
        if self.check_on_drop && !std::thread::panicking() {
            assert_eq!(self.violation(), None, "voice fixture recorded a World violation");
        }
    }
}

impl TraceDrain for Controller {
    fn next_row(&self) -> Option<(u64, PendingTrace)> {
        let mut state = self.state();
        if state.trace_held {
            return None;
        }
        state.world.trace.next_row()
    }

    fn completed(&self, through: u64, result: Result<(), TraceFailure>) {
        self.trace_outcome(match result {
            Ok(()) => Event::TraceFlushed { through },
            Err(_) => Event::TraceFailed,
        });
    }
}

impl DeviceControl for Controller {
    fn connect(&self) -> (u64, DeviceView) {
        let mut state = self.state();
        let generation = state.world.device.next_generation();
        (generation, self.apply(&mut state, generation, DeviceEvent::Connected))
    }

    fn observe(&self, generation: u64, change: DeviceEvent) -> DeviceView {
        self.apply(&mut self.state(), generation, change)
    }
}

/// # Errors
/// The I/O failure of opening the witness directory.
pub fn connector(endpoint: Endpoint, local: bool) -> Result<(impl LinkConnector, Arc<Controller>), crate::Error> {
    let witness = Witness::open(local && endpoint.tcp_addr().ip().is_loopback())?;
    let control = Controller::with_witness(witness);
    let connector = echo_wyoming::adapter::controlled_connector(endpoint, ClientOptions::default(), control.clone());
    Ok((connector, control))
}
