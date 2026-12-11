//! Replay the bounded projection from the same pre-prompt cursor on every poll.
use super::{Failure, Result, UNAVAILABLE};
use std::collections::HashSet;

pub(super) const SCRIPT: &str = include_str!("trace.sh");

pub(super) enum Outcome {
    Pending,
    Played,
    Failed(Failure),
}

enum Event {
    Start(u64),
    Endpoint(u64),
    End(u64),
    Played(u64),
    CallFailed(Option<u64>),
    Dropped(Option<u64>),
    Ignore,
}

pub(super) fn outcome(projection: &str) -> Result<Outcome> {
    let rows = projection.strip_suffix("end\n").ok_or(UNAVAILABLE)?;
    if !rows.is_empty() && !rows.ends_with('\n') {
        return Err(UNAVAILABLE);
    }
    let mut endpoints = HashSet::new();
    let mut events = Vec::new();
    for row in rows.split_terminator('\n') {
        let event = parse(row).ok_or(UNAVAILABLE)?;
        if let Event::Endpoint(run) = event {
            endpoints.insert(run);
        }
        events.push(event);
    }
    let mut active = None;
    for event in events {
        match event {
            Event::Start(run) => active = (!endpoints.contains(&run)).then_some(run),
            Event::End(run) if active == Some(run) => active = None,
            Event::Played(run) if active == Some(run) => return Ok(Outcome::Played),
            Event::CallFailed(run) if matches_run(active, run) => {
                return Ok(Outcome::Failed(Failure("setup_call_start_failed")));
            }
            Event::Dropped(run) if matches_run(active, run) => {
                return Ok(Outcome::Failed(Failure("setup_wake_dropped")));
            }
            _ => (),
        }
    }
    Ok(Outcome::Pending)
}

fn matches_run(active: Option<u64>, run: Option<u64>) -> bool {
    active.is_some() && (run.is_none() || active == run)
}

fn parse(row: &str) -> Option<Event> {
    let (event, fields) = row.split_once('\t')?;
    let (run, detail) = fields.split_once('\t')?;
    let run = if run == "-" {
        None
    } else {
        let digits = run.strip_prefix("run-")?;
        if digits.starts_with('0') || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(digits.parse().ok()?)
    };
    match (event, run, detail) {
        ("wyoming.run_started", Some(run), "-") => Some(Event::Start(run)),
        ("endpoint.session_started", Some(run), "-") => Some(Event::Endpoint(run)),
        ("wyoming.run_ended" | "run.ended" | "bridge.run_completed", Some(run), "-") => Some(Event::End(run)),
        ("reply.played", Some(run), "played") => Some(Event::Played(run)),
        ("call.start_failed", run, "-") => Some(Event::CallFailed(run)),
        ("wake.dropped", run, "local") => Some(Event::Dropped(run)),
        ("wake.dropped", Some(run), "-") => Some(Event::Dropped(Some(run))),
        ("wake.dropped", _, "other" | "-")
        | ("reply.played", _, "played" | "cut" | "-")
        | (
            "wyoming.run_started"
            | "endpoint.session_started"
            | "wyoming.run_ended"
            | "run.ended"
            | "bridge.run_completed",
            None,
            "-",
        ) => Some(Event::Ignore),
        _ => None,
    }
}
