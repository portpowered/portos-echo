use super::*;
use std::io::{self, Write};

fn step(state: &mut State, event: ToolsEvent) -> Option<ToolsCommand> {
    let out = apply(state, event);
    assert_eq!(Tools::check(state), Ok(()));
    out
}

fn apply(state: &mut State, event: ToolsEvent) -> Option<ToolsCommand> {
    let mut out = Commands::default();
    let now = Now {
        monotonic: Duration::ZERO,
        wall: std::time::UNIX_EPOCH,
    };
    Tools::on_event(state, &mut Event::Tools(event), now, &mut out);
    out.take_tools()
}

fn budget(state: &mut State, cap: u64) -> BudgetHandle {
    assert_eq!(step(state, ToolsEvent::OpenBudget { cap }), None);
    state.view().budget.handle.unwrap()
}

fn reserve(state: &mut State) -> EffectHandle {
    let Some(ToolsCommand::WriteReservation(effect)) = step(state, ToolsEvent::Reserve) else {
        unreachable!("reservation not admitted");
    };
    effect
}

#[test]
fn daily_budget_checks_spends_and_resets_on_a_new_day() {
    let mut state = State::default();
    let budget = budget(&mut state, 1);
    let admitted = Some(ToolsCommand::BudgetAdmitted);
    let refused = Some(ToolsCommand::BudgetRefused);
    assert_eq!(step(&mut state, ToolsEvent::CheckCall { budget, day: 10 }), admitted);
    assert_eq!(step(&mut state, ToolsEvent::CheckCall { budget, day: 10 }), admitted);
    assert_eq!(step(&mut state, ToolsEvent::AdmitTurn { budget, day: 10 }), admitted);
    assert_eq!(state.view().budget.used, 1);
    assert_eq!(step(&mut state, ToolsEvent::AdmitTurn { budget, day: 10 }), refused);
    assert_eq!(step(&mut state, ToolsEvent::CheckCall { budget, day: 10 }), refused);
    // A clock moving back never reopens the day.
    assert_eq!(step(&mut state, ToolsEvent::CheckCall { budget, day: 9 }), refused);
    assert_eq!(step(&mut state, ToolsEvent::AdmitTurn { budget, day: 11 }), admitted);
    assert_eq!(state.view().budget.day, Some(11));
}

#[test]
fn a_retired_budget_is_refused_without_spending() {
    let mut state = State::default();
    let old = budget(&mut state, 5);
    let new = budget(&mut state, 5);
    assert_eq!(
        step(&mut state, ToolsEvent::AdmitTurn { budget: old, day: 1 }),
        Some(ToolsCommand::BudgetRefused)
    );
    assert_eq!(state.view().budget.handle, Some(new));
    assert_eq!(state.view().budget.used, 0);
    assert_eq!(state.view().ignored, 1);
}

#[test]
fn one_effect_runs_only_after_its_written_reservation() {
    let mut state = State::default();
    let effect = reserve(&mut state);
    // Overlapping effects are admitted side by side.
    let other = reserve(&mut state);
    assert_ne!(effect, other);
    assert_eq!((state.view().reserving, state.view().refused), (2, 0));
    let written = ToolsEvent::Reserved {
        effect,
        receipt: Reservation::Written,
    };
    assert_eq!(step(&mut state, written), Some(ToolsCommand::RunEffect(effect)));
    // A replayed receipt cannot run the effect again.
    assert_eq!(step(&mut state, written), None);
    let completed = ToolsEvent::Completed {
        effect,
        outcome: EffectOutcome::Succeeded,
    };
    // Completing before its written receipt is ignored.
    let early = ToolsEvent::Completed {
        effect: other,
        outcome: EffectOutcome::Succeeded,
    };
    assert_eq!(step(&mut state, early), None);
    assert_eq!(step(&mut state, completed), None);
    assert_eq!(step(&mut state, completed), None);
    let view = state.view();
    assert_eq!(
        (
            view.reserved,
            view.completed,
            view.ignored,
            view.reserving,
            view.running
        ),
        (1, 1, 3, 1, 0)
    );
}

#[test]
fn the_effect_table_is_bounded() {
    let mut state = State::default();
    let held: Vec<_> = (0..MAX_EFFECTS).map(|_| reserve(&mut state)).collect();
    assert_eq!(step(&mut state, ToolsEvent::Reserve), None);
    assert_eq!(state.view().refused, 1);
    step(&mut state, ToolsEvent::Abandoned { effect: held[3] });
    assert!(reserve(&mut state).0 > held[MAX_EFFECTS - 1].0);
}

#[test]
fn duplicate_and_failed_reservations_never_run() {
    let mut state = State::default();
    for (receipt, refused, failed) in [(Reservation::Duplicate, 1, 0), (Reservation::Failed, 1, 1)] {
        let effect = reserve(&mut state);
        assert_eq!(step(&mut state, ToolsEvent::Reserved { effect, receipt }), None);
        let late = ToolsEvent::Completed {
            effect,
            outcome: EffectOutcome::Succeeded,
        };
        assert_eq!(step(&mut state, late), None);
        let view = state.view();
        assert_eq!(
            (view.refused, view.failed, view.completed, view.reserved),
            (refused, failed, 0, 0)
        );
    }
}

#[test]
fn abandoned_and_failed_effects_free_the_slot_and_stale_ids_do_not() {
    let mut state = State::default();
    let first = reserve(&mut state);
    assert_eq!(step(&mut state, ToolsEvent::Abandoned { effect: first }), None);
    let second = reserve(&mut state);
    assert_ne!(first, second);
    let retired = ToolsEvent::Abandoned { effect: first };
    assert_eq!(step(&mut state, retired), None);
    assert_eq!(state.view().reserving, 1);
    let written = ToolsEvent::Reserved {
        effect: second,
        receipt: Reservation::Written,
    };
    step(&mut state, written);
    for outcome in [EffectOutcome::Failed, EffectOutcome::Denied] {
        let completed = ToolsEvent::Completed {
            effect: second,
            outcome,
        };
        step(&mut state, completed);
    }
    let view = state.view();
    assert_eq!((view.abandoned, view.failed, view.refused, view.ignored), (1, 1, 0, 2));
    assert_eq!((view.reserving, view.running), (0, 0));
}

const NO_EFFECT: EffectHandle = EffectHandle(NonZeroU64::MAX);

#[derive(Clone, Copy, Debug)]
enum ToolStep {
    OpenBudget,
    CheckCall,
    AdmitTurn,
    Reserve,
    Reserved(Reservation),
    Completed(EffectOutcome),
    Abandoned,
}

fn effect_in(state: &State, phase: EffectPhase) -> Option<EffectHandle> {
    state
        .slots
        .iter()
        .flatten()
        .find_map(|&(effect, held)| (held == phase).then_some(effect))
}

impl ToolStep {
    fn event(self, state: &State) -> ToolsEvent {
        let budget = state.view().budget.handle.unwrap_or(BudgetHandle(NonZeroU64::MAX));
        let reserving = effect_in(state, EffectPhase::Reserving);
        let running = effect_in(state, EffectPhase::Running);
        match self {
            Self::OpenBudget => ToolsEvent::OpenBudget { cap: 1 },
            Self::CheckCall => ToolsEvent::CheckCall { budget, day: 1 },
            Self::AdmitTurn => ToolsEvent::AdmitTurn { budget, day: 1 },
            Self::Reserve => ToolsEvent::Reserve,
            Self::Reserved(receipt) => ToolsEvent::Reserved {
                effect: reserving.unwrap_or(NO_EFFECT),
                receipt,
            },
            Self::Completed(outcome) => ToolsEvent::Completed {
                effect: running.unwrap_or(NO_EFFECT),
                outcome,
            },
            Self::Abandoned => ToolsEvent::Abandoned {
                effect: reserving.or(running).unwrap_or(NO_EFFECT),
            },
        }
    }
}

fn seed_effects(state: &mut State) -> [EffectHandle; 2] {
    let budget = budget(state, 1);
    assert_eq!(
        step(state, ToolsEvent::AdmitTurn { budget, day: 1 }),
        Some(ToolsCommand::BudgetAdmitted)
    );
    let effect = reserve(state);
    assert_eq!(
        step(
            state,
            ToolsEvent::Reserved {
                effect,
                receipt: Reservation::Written
            }
        ),
        Some(ToolsCommand::RunEffect(effect))
    );
    [effect, reserve(state)]
}

fn tool_history(seeded: bool, history: &[ToolStep]) {
    let mut state = State::default();
    let mut issued = [NO_EFFECT; 4];
    if seeded {
        issued[..2].copy_from_slice(&seed_effects(&mut state));
    }
    assert_eq!(Tools::check(&state), Ok(()));
    for (index, &action) in history.iter().enumerate() {
        let event = action.event(&state);
        let command = apply(&mut state, event);
        assert_eq!(
            Tools::check(&state),
            Ok(()),
            "seeded={seeded}: {:?}",
            &history[..=index]
        );
        if let Some(ToolsCommand::WriteReservation(effect)) = command {
            issued[index + 2] = effect;
        }
    }
    for effect in issued {
        assert_eq!(
            apply(&mut state, ToolsEvent::Abandoned { effect }),
            None,
            "seeded={seeded}: {history:?} -> Abandoned"
        );
        assert_eq!(
            Tools::check(&state),
            Ok(()),
            "seeded={seeded}: {history:?} -> Abandoned"
        );
    }
    let view = state.view();
    assert_eq!((view.reserving, view.running), (0, 0), "seeded={seeded}: {history:?}");
    assert!(view.budget.used <= view.budget.cap, "seeded={seeded}: {history:?}");
}

#[test]
fn every_sequence_up_to_n_keeps_check() {
    use ToolStep::{Abandoned, AdmitTurn, CheckCall, Completed, OpenBudget, Reserve, Reserved};
    const N: u32 = 2;
    let alphabet = [
        OpenBudget,
        CheckCall,
        AdmitTurn,
        Reserve,
        Reserved(Reservation::Written),
        Reserved(Reservation::Duplicate),
        Reserved(Reservation::Failed),
        Completed(EffectOutcome::Succeeded),
        Completed(EffectOutcome::ToolError),
        Completed(EffectOutcome::Failed),
        Completed(EffectOutcome::Denied),
        Abandoned,
    ];
    let mut count = 0;
    for length in 0..=N {
        for mut encoded in 0..alphabet.len().pow(length) {
            let mut history = [OpenBudget; N as usize];
            let history = &mut history[..length as usize];
            for action in history.iter_mut().rev() {
                *action = alphabet[encoded % alphabet.len()];
                encoded /= alphabet.len();
            }
            for seeded in [false, true] {
                tool_history(seeded, history);
                count += 1;
            }
        }
    }
    assert_eq!(count, 314);
    writeln!(
        io::stdout().lock(),
        "tools sequences={count} bound={N} reserving=0 running=0 cleanup_run_commands=0 spent_within_cap=true"
    )
    .unwrap();
}
