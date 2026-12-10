use super::*;
use echo_core_api::{Clock, PausedClock, TraceRow};
use std::{
    io::{self, Write},
    time::UNIX_EPOCH,
};

fn row(id: usize) -> Event<'static> {
    Event::TraceRow(Some(PendingTrace {
        row: TraceRow {
            event: "fixture".into(),
            elapsed_ms: 0,
            mode: "api_key",
            run: Some(id.to_string()),
            fields: std::iter::empty().collect(),
            payload_fields: &[],
            limit: 4096,
        },
        receipt: None,
    }))
}

fn fill(state: &mut State, clock: &PausedClock, out: &mut Commands) {
    for id in 0..CAPACITY {
        let mut event = row(id);
        Trace::on_event(state, &mut event, clock.now(), out);
        assert!(matches!(event, Event::TraceRow(None)));
    }
}

#[test]
fn full_ring_rejects_without_eviction_and_drains_in_admission_order() {
    let mut state = State::default();
    let mut clock = PausedClock::new(UNIX_EPOCH);
    let mut out = Commands::default();
    fill(&mut state, &clock, &mut out);
    let mut overflow = row(CAPACITY);
    Trace::on_event(&mut state, &mut overflow, clock.now(), &mut out);
    assert!(matches!(overflow, Event::TraceRow(Some(_))));
    assert!(!out.take_trace_wake());
    assert_eq!(Trace::next_deadline(&state), Some(TICK));
    assert!(state.next_row().is_none());
    clock.advance(TICK);
    Trace::on_tick(&mut state, clock.now(), &mut out);
    assert!(out.take_trace_wake());
    state.close();
    for id in 0..CAPACITY {
        let (sequence, row) = state.next_row().unwrap();
        assert_eq!(row.row.run, Some(id.to_string()));
        assert_eq!(state.pending_rows(), CAPACITY - id);
        Trace::on_event(
            &mut state,
            &mut Event::TraceFlushed { through: sequence },
            clock.now(),
            &mut out,
        );
    }
    Trace::on_event(&mut state, &mut overflow, clock.now(), &mut out);
    assert!(matches!(overflow, Event::TraceRow(Some(_))));
    assert!(state.next_row().is_none());
    assert_eq!(Trace::check(&state), Ok(()));
    assert_eq!(Trace::next_deadline(&state), None);
}

#[test]
fn failed_write_retires_in_flight_row_and_keeps_failure_in_world() {
    let mut state = State::default();
    let clock = PausedClock::new(UNIX_EPOCH);
    let mut out = Commands::default();
    Trace::on_event(&mut state, &mut row(0), clock.now(), &mut out);
    state.close();
    let (sequence, _) = state.next_row().unwrap();
    assert_eq!(state.pending_rows(), 1);
    Trace::on_event(
        &mut state,
        &mut Event::TraceFlushed { through: sequence + 1 },
        clock.now(),
        &mut out,
    );
    assert_eq!(state.pending_rows(), 1);
    Trace::on_event(&mut state, &mut Event::TraceFailed, clock.now(), &mut out);
    assert_eq!(state.pending_rows(), 0);
    assert!(state.writer_failed());
}

#[derive(Clone, Copy, Debug)]
enum WriterStep {
    Row,
    Tick,
    Handoff,
    MatchingFlush,
    MismatchedFlush,
}

impl WriterStep {
    fn apply(self, state: &mut State, clock: &mut PausedClock, history: &[Self]) {
        let mut out = Commands::default();
        match self {
            Self::Row => {
                let mut event = row(usize::try_from(state.last_sequence + 1).unwrap());
                Trace::on_event(state, &mut event, clock.now(), &mut out);
                assert!(matches!(event, Event::TraceRow(None)), "{history:?}");
            }
            Self::Tick => {
                clock.advance(TICK);
                Trace::on_tick(state, clock.now(), &mut out);
            }
            Self::Handoff => {
                if let Some((sequence, row)) = state.next_row() {
                    assert_eq!(row.row.run, Some(sequence.to_string()), "{history:?}");
                    assert_eq!(state.in_flight, Some(sequence), "{history:?}");
                }
            }
            Self::MatchingFlush | Self::MismatchedFlush => {
                let pending = state.in_flight;
                let before = state.pending_rows();
                let matching = matches!(self, Self::MatchingFlush);
                let through = if matching { pending.unwrap_or(0) } else { 0 };
                Trace::on_event(state, &mut Event::TraceFlushed { through }, clock.now(), &mut out);
                assert_eq!(
                    state.in_flight,
                    if matching { None } else { pending },
                    "{history:?} -> {self:?}"
                );
                assert_eq!(
                    state.pending_rows(),
                    before - usize::from(matching && pending.is_some()),
                    "{history:?} -> {self:?}"
                );
            }
        }
        assert_eq!(Trace::check(state), Ok(()), "{history:?} applied {self:?}");
    }
}

#[test]
fn every_sequence_up_to_n_keeps_check() {
    use WriterStep::{Handoff, MatchingFlush, MismatchedFlush, Row, Tick};
    const N: u32 = 5;
    let alphabet = [Row, Tick, Handoff, MatchingFlush, MismatchedFlush];
    let mut count = 0;
    for length in 0..=N {
        for mut encoded in 0..alphabet.len().pow(length) {
            let mut history = [Row; N as usize];
            let history = &mut history[..length as usize];
            for action in history.iter_mut().rev() {
                *action = alphabet[encoded % alphabet.len()];
                encoded /= alphabet.len();
            }
            let mut state = State::default();
            let mut clock = PausedClock::new(UNIX_EPOCH);
            assert_eq!(Trace::check(&state), Ok(()));
            for (index, &action) in history.iter().enumerate() {
                action.apply(&mut state, &mut clock, &history[..=index]);
            }
            let drain = (0..N).flat_map(|_| [Handoff, MatchingFlush]);
            for action in [Tick, MatchingFlush].into_iter().chain(drain) {
                action.apply(&mut state, &mut clock, history);
            }
            assert_eq!(
                (state.pending_rows(), state.in_flight, Trace::next_deadline(&state)),
                (0, None, None),
                "{history:?} after draining"
            );
            count += 1;
        }
    }
    assert_eq!(count, 3906);
    writeln!(
        io::stdout().lock(),
        "trace sequences={count} bound={N} mismatched_flush=retains matching_flush=clears pending_rows=0 in_flight=None deadline=None"
    )
    .unwrap();
}
