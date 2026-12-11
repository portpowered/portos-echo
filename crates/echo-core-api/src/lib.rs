//! The synchronous World interface shared by the controller and its services.
mod call;
mod delegation;
mod device;
mod pacer;
mod portos;
mod session;
mod support;
mod timers;
mod trace;

pub use call::*;
pub use delegation::*;
pub use device::{CapturePrivacy, DeviceControl, DeviceEvent, DeviceState, DeviceView, LinkState};
pub use pacer::*;
pub use portos::*;
pub use support::backoff::Backoff;
// The clock seam is shared with every Port OS client.
pub use portos_types::clock::{Clock, Now, PausedClock, SystemClock};
pub use session::*;
pub use support::rng::{EntropyUnavailable, OsRng, Rng, SeededRng};
pub use timers::{CORE_TICK, TimersCommand, TimersEvent, TimersView, WakeId, WakeIdRef};
pub use trace::{PendingTrace, TraceDrain, TraceFailure, TraceRow};

use std::time::Duration;

pub enum Event<'a> {
    Device { generation: u64, change: DeviceEvent },
    TraceRow(Option<PendingTrace>),
    TraceFlushed { through: u64 },
    TraceFailed,
    Pacer(PacerEvent),
    Session(SessionEvent),
    Call(CallEvent<'a>),
    Delegation(DelegationEvent<'a>),
    Tools(ToolsEvent),
    Portos(PortosEvent<'a>),
    Timers(TimersEvent<'a>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Device,
    TraceRow,
    TraceFlushed,
    TraceFailed,
    Pacer,
    Session,
    Call,
    Delegation,
    Tools,
    Portos,
    Timers,
}

pub enum Command {
    ApplyDeviceView { generation: u64, view: DeviceView },
    Pacer(PacerCommand),
    Session(SessionCommand),
    Call(CallCommand),
    Timers(TimersCommand),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    ApplyDeviceView,
    DrainTrace,
    WriteFrame,
    LipBatch,
    MouthChanged,
    PlayoutFinished,
    StartCapture,
    StopCapture,
    EndSession,
    CutReply,
    OpenCall,
    CloseCall,
    SessionToolDecision,
    OpenPeer,
    ClosePeer,
    ResetReceive,
    DeliverRemoteAudio,
    SendUplinkFrame,
    DropBacklog,
    Interrupt,
    DispatchTool,
    CancelTool,
    AnswerTool,
    BudgetOutcome,
    WriteReservation,
    RunEffect,
    RecordRelink,
    RecordScopeDenial,
    DeliverWake,
    CancelSession,
}

#[derive(Default)]
pub struct Commands {
    device: Option<Command>,
    drain_trace: bool,
    pacer: PacerCommands,
    session: SessionCommands,
    call: CallCommands,
    delegation: DelegationCommands,
    tools: ToolsCommands,
    portos: PortosCommands,
    timers: Option<TimersCommand>,
}

impl Commands {
    pub fn publish_device_view(&mut self, generation: u64, view: DeviceView) {
        self.device = Some(Command::ApplyDeviceView { generation, view });
    }

    pub fn take(&mut self) -> Option<Command> {
        self.device.take()
    }

    pub fn drain_trace(&mut self) {
        self.drain_trace = true;
    }

    pub fn take_trace_wake(&mut self) -> bool {
        std::mem::take(&mut self.drain_trace)
    }

    pub fn pacer(&mut self) -> &mut PacerCommands {
        &mut self.pacer
    }

    pub fn session(&mut self) -> &mut SessionCommands {
        &mut self.session
    }

    pub fn take_session(&mut self) -> SessionCommands {
        std::mem::take(&mut self.session)
    }

    pub fn take_pacer(&mut self) -> PacerCommands {
        std::mem::take(&mut self.pacer)
    }

    pub fn call(&mut self) -> &mut CallCommands {
        &mut self.call
    }

    pub fn take_call(&mut self) -> CallCommands {
        std::mem::take(&mut self.call)
    }

    pub fn delegation(&mut self) -> &mut DelegationCommands {
        &mut self.delegation
    }

    pub fn take_delegation(&mut self) -> Option<DelegationCommand> {
        self.delegation.command.take()
    }

    pub fn tools(&mut self) -> &mut ToolsCommands {
        &mut self.tools
    }

    pub fn take_tools(&mut self) -> Option<ToolsCommand> {
        self.tools.command.take()
    }

    pub fn portos(&mut self) -> &mut PortosCommands {
        &mut self.portos
    }

    pub fn take_portos(&mut self) -> Option<PortosCommand> {
        self.portos.command.take()
    }

    pub fn timer(&mut self, command: TimersCommand) {
        self.timers = Some(command);
    }

    pub fn take_timer(&mut self) -> Option<TimersCommand> {
        self.timers.take()
    }
}

/// One safe invariant failure, with no transport or customer payloads.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken {
    pub field: &'static str,
    pub expected: &'static str,
    pub actual: &'static str,
}

pub trait Subsystem {
    type State;
    const INPUTS: &'static [EventKind];
    const OUTPUTS: &'static [CommandKind];

    fn on_event(state: &mut Self::State, event: &mut Event, now: Now, out: &mut Commands);
    fn on_tick(_state: &mut Self::State, _now: Now, _out: &mut Commands) {}
    fn next_deadline(state: &Self::State) -> Option<Duration>;
    /// # Errors
    /// Reports the first broken invariant, if any.
    fn check(state: &Self::State) -> Result<(), Broken>;
}

/// The core loop's state. Subsystems step in a fixed order: device, the voice
/// slot (session, pacer, call, delegation, tools), Port OS, timers and trace.
pub struct World<D: Subsystem, P: Subsystem, O: Subsystem, M: Subsystem, T: Subsystem, C, R> {
    pub device: D::State,
    pub pacer: P::State,
    pub portos: O::State,
    pub timers: M::State,
    pub trace: T::State,
    pub clock: C,
    pub rng: R,
}

impl<D: Subsystem, P: Subsystem, O: Subsystem, M: Subsystem, T: Subsystem, C: Clock, R: Rng>
    World<D, P, O, M, T, C, R>
{
    pub fn step(&mut self, event: &mut Event, out: &mut Commands) {
        let now = self.clock.now();
        D::on_event(&mut self.device, event, now, out);
        P::on_event(&mut self.pacer, event, now, out);
        O::on_event(&mut self.portos, event, now, out);
        M::on_event(&mut self.timers, event, now, out);
        T::on_event(&mut self.trace, event, now, out);
    }

    /// The core tick: Port OS, timers and trace, in step order. The device and
    /// the voice slot keep their own wakes, so no reply frame or mouth change
    /// waits for a tick.
    pub fn tick(&mut self, out: &mut Commands) {
        let now = self.clock.now();
        O::on_tick(&mut self.portos, now, out);
        M::on_tick(&mut self.timers, now, out);
        T::on_tick(&mut self.trace, now, out);
    }

    /// Tick the mouth on its own wake, independent of PCM offers and trace flushes.
    pub fn tick_pacer(&mut self, out: &mut Commands) {
        P::on_tick(&mut self.pacer, self.clock.now(), out);
    }

    /// The earliest deadline among the subsystems the core tick runs.
    #[must_use]
    pub fn core_deadline(&self) -> Option<Duration> {
        [
            O::next_deadline(&self.portos),
            M::next_deadline(&self.timers),
            T::next_deadline(&self.trace),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// # Errors
    /// Reports the first broken invariant, if any.
    pub fn check(&self) -> Result<(), Broken> {
        D::check(&self.device)?;
        P::check(&self.pacer)?;
        O::check(&self.portos)?;
        M::check(&self.timers)?;
        T::check(&self.trace)
    }
}
