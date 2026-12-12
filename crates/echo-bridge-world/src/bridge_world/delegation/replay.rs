//! P3: one synthetic, tick-stamped delegated tool call replayed through the
//! production ports and the ordered World step, twice, on the paused clock.
use super::{BudgetPort, Controller, DelegationPort, EffectLease};
use echo_core_api::{
    DelegationCommand, DelegationEvent, DelegationHandle, DelegationView, EffectHandle, EffectOutcome, Reservation,
    ToolWork, ToolsView,
};
use std::{io::Write, sync::Arc, time::Duration};

const SEED: u64 = 0x00b1_0002;

#[derive(Clone, Copy, Debug)]
enum Ingress {
    Bind,
    OpenBudget(u64),
    CheckCall(u64),
    TurnStarted(&'static str),
    AdmitTurn(u64),
    BudgetRefused,
    ToolRequested,
    Reserve,
    Reserved(Reservation),
    Completed(EffectOutcome),
    Settled,
    TurnFinished(&'static str),
    Release,
    /// A completion of the released generation.
    RetiredSettled,
}

/// What the production port reported for one ingress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reported {
    Nothing,
    Delegation(Option<DelegationCommand>),
    Budget(bool),
    Reservation(Option<EffectHandle>),
    Run(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    tick: u64,
    reported: Reported,
    monotonic: Duration,
    delegation: DelegationView,
    turn: Option<String>,
    tools: ToolsView,
}

const RECORDING: &[(u64, Ingress)] = &[
    (0, Ingress::Bind),
    (0, Ingress::OpenBudget(1)),
    (5, Ingress::CheckCall(7)),
    (10, Ingress::TurnStarted("turn-1")),
    (10, Ingress::AdmitTurn(7)),
    (20, Ingress::ToolRequested),
    (20, Ingress::Reserve),
    (25, Ingress::Reserved(Reservation::Written)),
    (40, Ingress::Completed(EffectOutcome::Succeeded)),
    (40, Ingress::Settled),
    (45, Ingress::Settled),
    (50, Ingress::TurnFinished("turn-1")),
    (60, Ingress::TurnStarted("turn-2")),
    (60, Ingress::AdmitTurn(7)),
    (60, Ingress::BudgetRefused),
    (70, Ingress::TurnFinished("turn-2")),
    (80, Ingress::Release),
    (90, Ingress::RetiredSettled),
];

#[derive(Default)]
struct Rig {
    call: Option<DelegationPort>,
    handle: Option<DelegationHandle>,
    budget: Option<BudgetPort>,
    lease: Option<EffectLease>,
    request: u64,
}

impl Rig {
    fn delegation<'a>(&self, event: impl FnOnce(DelegationHandle) -> DelegationEvent<'a>) -> Reported {
        Reported::Delegation(self.call.as_ref().and_then(|port| port.send(event)))
    }

    fn apply(&mut self, world: &Arc<Controller>, ingress: Ingress) -> Reported {
        let budget = |rig: &Self, admit: bool, day| {
            Reported::Budget(rig.budget.as_ref().is_some_and(
                |port| {
                    if admit { port.admit(day) } else { port.check(day) }
                },
            ))
        };
        match ingress {
            Ingress::Bind => {
                self.call = DelegationPort::bind(world.clone());
                self.handle = self.call.as_ref().map(|port| port.call);
                Reported::Nothing
            }
            Ingress::OpenBudget(cap) => {
                self.budget = Some(BudgetPort::open(cap));
                Reported::Nothing
            }
            Ingress::CheckCall(day) => budget(self, false, day),
            Ingress::AdmitTurn(day) => budget(self, true, day),
            Ingress::TurnStarted(turn) => self.delegation(|call| DelegationEvent::TurnStarted { call, turn }),
            Ingress::BudgetRefused => self.delegation(|call| DelegationEvent::BudgetRefused { call }),
            Ingress::TurnFinished(turn) => self.delegation(|call| DelegationEvent::TurnFinished { call, turn }),
            Ingress::ToolRequested => {
                let work = ToolWork::Dispatch;
                let reported = self.delegation(|call| DelegationEvent::ToolRequested { call, work });
                if let Reported::Delegation(Some(DelegationCommand::Dispatch { request, .. })) = reported {
                    self.request = request;
                }
                reported
            }
            Ingress::Settled => {
                let request = self.request;
                self.delegation(|call| DelegationEvent::Settled { call, request })
            }
            other => self.effect(world, other),
        }
    }

    fn effect(&mut self, world: &Arc<Controller>, ingress: Ingress) -> Reported {
        match ingress {
            Ingress::Reserve => {
                self.lease = EffectLease::reserve(world.clone());
                Reported::Reservation(self.lease.as_ref().and_then(|lease| lease.effect))
            }
            Ingress::Reserved(receipt) => {
                Reported::Run(self.lease.as_mut().is_some_and(|lease| lease.reserved(receipt)))
            }
            Ingress::Completed(outcome) => {
                if let Some(lease) = self.lease.take() {
                    lease.complete(outcome);
                }
                Reported::Nothing
            }
            Ingress::Release => {
                self.call = None;
                Reported::Nothing
            }
            Ingress::RetiredSettled => {
                let (Some(call), request) = (self.handle, self.request) else {
                    return Reported::Nothing;
                };
                let event = DelegationEvent::Settled { call, request };
                Reported::Delegation(world.delegation_step(&mut world.state(), event))
            }
            _ => Reported::Nothing,
        }
    }
}

fn frame(world: &Controller, tick: u64, reported: Reported) -> Frame {
    let state = world.state();
    let voice = &state.world.pacer;
    Frame {
        tick,
        reported,
        monotonic: echo_core_api::Clock::now(&state.world.clock).monotonic,
        delegation: voice.delegation.view(),
        turn: voice.delegation.turn().map(str::to_owned),
        tools: voice.tools.view(),
    }
}

/// Feed the recording into a fresh seeded World on the paused clock.
async fn replay(recording: &[(u64, Ingress)]) -> Vec<Frame> {
    let world = Controller::seeded(SEED);
    let scoped = world.clone();
    crate::bridge_world::scope(world.clone(), None, async move {
        let (mut rig, mut at, mut frames) = (Rig::default(), 0, Vec::new());
        for &(tick, ingress) in recording {
            tokio::time::advance(Duration::from_millis(tick - at)).await;
            at = tick;
            let reported = rig.apply(&scoped, ingress);
            assert_eq!(scoped.state().world.check(), Ok(()), "tick {tick} {ingress:?}");
            frames.push(frame(&scoped, tick, reported));
        }
        frames
    })
    .await
}

/// The first differing field of each differing tick.
fn diff(left: &[Frame], right: &[Frame]) -> Vec<String> {
    let fields = |frame: &Frame| -> Vec<(&'static str, String)> {
        let (d, t) = (frame.delegation.clone(), frame.tools);
        vec![
            ("tick", format!("{}", frame.tick)),
            ("reported", format!("{:?}", frame.reported)),
            ("monotonic", format!("{:?}", frame.monotonic)),
            ("delegation.handle", format!("{:?}", d.handle)),
            ("delegation.turn", format!("{:?}", frame.turn)),
            ("delegation.turns", format!("{}", d.turns)),
            ("delegation.refused", format!("{}", d.refused)),
            ("delegation.interrupt_due", format!("{:?}", d.interrupt_due)),
            ("delegation.pending", format!("{:?}", d.pending)),
            ("delegation.answered", format!("{}", d.answered)),
            ("delegation.ignored", format!("{}", d.ignored)),
            ("tools.budget", format!("{:?}", t.budget)),
            ("tools.reserving", format!("{}", t.reserving)),
            ("tools.running", format!("{}", t.running)),
            ("tools.reserved", format!("{}", t.reserved)),
            ("tools.refused", format!("{}", t.refused)),
            ("tools.completed", format!("{}", t.completed)),
            ("tools.failed", format!("{}", t.failed)),
            ("tools.abandoned", format!("{}", t.abandoned)),
            ("tools.ignored", format!("{}", t.ignored)),
        ]
    };
    let mut out = Vec::new();
    for index in 0..left.len().max(right.len()) {
        let (a, b) = (left.get(index).map(fields), right.get(index).map(fields));
        let Some((a, b)) = a.zip(b) else {
            out.push(format!("step {index}: missing frame"));
            continue;
        };
        if let Some(((field, x), (_, y))) = a.iter().zip(&b).find(|((_, x), (_, y))| x != y) {
            out.push(format!("step {index} tick {}: {field}: {x} != {y}", left[index].tick));
        }
    }
    out
}

fn print(diffs: &[String]) {
    writeln!(std::io::stdout(), "World per-tick diff: {diffs:?}").unwrap();
}

fn changed(at: usize, ingress: Ingress) -> Vec<(u64, Ingress)> {
    let mut recording = RECORDING.to_vec();
    recording[at].1 = ingress;
    recording
}

#[tokio::test(start_paused = true)]
async fn world_delegation_replay_is_identical_per_tick() {
    let first = replay(RECORDING).await;
    let second = replay(RECORDING).await;
    let diffs = diff(&first, &second);
    print(&diffs);
    assert_eq!(diffs, Vec::<String>::new());
    // Every recorded ingress but the refused admission (a pure query) is a
    // World transition.
    let unchanged: Vec<usize> = first
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| {
            let (before, after) = (&pair[0], &pair[1]);
            (&before.delegation, &before.turn, before.tools) == (&after.delegation, &after.turn, after.tools)
        })
        .map(|(index, _)| index + 1)
        .collect();
    assert_eq!(unchanged, [13]);
    let call = first[0].delegation.handle.unwrap();
    let reported: Vec<_> = first.iter().map(|frame| frame.reported).collect();
    let Reported::Reservation(Some(effect)) = reported[6] else {
        unreachable!("no reservation at tick 20")
    };
    let due = Duration::from_millis(60) + echo_core_api::INTERRUPT_GRACE;
    assert_eq!(
        reported,
        [
            Reported::Nothing,
            Reported::Nothing,
            Reported::Budget(true),
            Reported::Delegation(None),
            Reported::Budget(true),
            Reported::Delegation(Some(DelegationCommand::Dispatch { call, request: 1 })),
            Reported::Reservation(Some(effect)),
            Reported::Run(true),
            Reported::Nothing,
            Reported::Delegation(Some(DelegationCommand::Answer { call, request: 1 })),
            Reported::Delegation(None),
            Reported::Delegation(None),
            Reported::Delegation(None),
            Reported::Budget(false),
            Reported::Delegation(Some(DelegationCommand::Interrupt { call, due })),
            Reported::Delegation(None),
            Reported::Nothing,
            Reported::Delegation(None),
        ]
    );
    let last = first.last().unwrap();
    assert_eq!(
        (
            last.tools.reserved,
            last.tools.completed,
            last.tools.reserving + last.tools.running,
            last.tools.budget.used
        ),
        (1, 1, 0, 1)
    );
    // Duplicate completion and the retired generation's completion are ignored.
    assert_eq!((last.delegation.answered, last.delegation.ignored), (1, 2));
    assert_eq!((last.delegation.handle, last.delegation.turns), (None, 2));
}

#[tokio::test(start_paused = true)]
async fn world_delegation_replay_reports_a_changed_completion() {
    let baseline = replay(RECORDING).await;
    let failed = replay(&changed(8, Ingress::Completed(EffectOutcome::Failed))).await;
    let diffs = diff(&baseline, &failed);
    print(&diffs);
    assert_eq!(
        diffs.first().map(String::as_str),
        Some("step 8 tick 40: tools.completed: 1 != 0")
    );
    assert!(diffs.iter().all(|line| line.contains("tools.completed")));
    // A duplicate journal receipt never runs the effect and changes the result.
    let duplicate = replay(&changed(7, Ingress::Reserved(Reservation::Duplicate))).await;
    let diffs = diff(&baseline, &duplicate);
    assert_eq!(
        diffs.first().map(String::as_str),
        Some("step 7 tick 25: reported: Run(true) != Run(false)")
    );
    assert_eq!(duplicate.last().unwrap().tools.reserved, 0);
}
