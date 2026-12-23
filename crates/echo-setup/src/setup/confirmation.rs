//! Paired fresh log evidence, without exposing either log or cursor.
use super::wake::{bounded, valid_cursor};
use crate::{
    Failure, Result,
    adb::Adb,
    cli::{InstallPath, Options},
};
use std::time::Duration;
use tokio::time::Instant;

mod trace;

const UNAVAILABLE: Failure = Failure("setup_wake_unavailable");
/// The deadline passed while the log showed no fresh wake: the release is
/// installed and admits voice, but nobody said Computer in time.
const UNHEARD: Failure = Failure("setup_wake_unheard");

/// Wake, link, run admission and playback from the same invocation's log baselines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfirmationEvidence {
    pub detected: bool,
    pub linked: bool,
    pub run_started: bool,
    playback: Playback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Playback {
    Pending,
    Played,
}

impl ConfirmationEvidence {
    #[must_use]
    pub fn complete(self) -> bool {
        self.detected && self.linked && self.run_started && self.playback == Playback::Played
    }
}

/// Capture immediately before the wake instruction, after the runtime starts.
/// Both cursors and every later read use the same selected device and deadline.
pub struct WakeConfirmation {
    adb: Adb,
    cursors: Vec<String>,
    deadline: Instant,
}

impl WakeConfirmation {
    /// # Errors
    /// Fixed selection, timeout or unsafe/missing trace/log categories.
    pub async fn begin(options: &Options, deadline: Instant) -> Result<Self> {
        bounded(deadline, async {
            let mut adb = Adb::discover(options.adb.as_deref())?;
            adb.select(options.serial.as_deref()).await?;
            Self::selected(adb, deadline).await
        })
        .await
    }

    pub(super) async fn selected(adb: Adb, deadline: Instant) -> Result<Self> {
        bounded(deadline, async {
            let (success, output) = adb.script("confirm-cursor").await?;
            if !success {
                return Err(Failure("setup_wake_unavailable"));
            }
            let count = if adb.owner() == InstallPath::A2 { 1 } else { 2 };
            Ok(Self {
                adb,
                cursors: cursors(&output, count)?,
                deadline,
            })
        })
        .await
    }

    /// Never rebaseline after log replacement, truncation or prefix rewrite.
    /// # Errors
    /// Fixed observation/deadline categories; never logs or identifiers.
    pub async fn observe(&self) -> Result<ConfirmationEvidence> {
        bounded(self.deadline, async {
            let mut operation = String::from("confirm-check");
            for cursor in &self.cursors {
                use std::fmt::Write as _;
                write!(operation, " '{cursor}'").map_err(|_| Failure("setup_wake_unavailable"))?;
            }
            let (success, output) = self.adb.script(&operation).await?;
            if !success {
                return Err(Failure("setup_wake_unavailable"));
            }
            let observed = evidence(&output)?;
            let cursor = self.cursors.last().ok_or(UNAVAILABLE)?;
            let projection = self.adb.setup_trace(cursor, trace::SCRIPT).await?;
            observe_reply(observed, &projection)
        })
        .await
    }

    /// # Errors
    /// Fixed observation failure or the absolute setup deadline; no partial success.
    /// The deadline is `setup_wake_unheard` when the log was read and showed no fresh wake;
    /// once a wake is seen, or before any read completes, it stays `setup_timeout`.
    pub async fn wait(&self) -> Result<ConfirmationEvidence> {
        wait_for_reply(self.deadline, || self.observe()).await
    }
}

async fn wait_for_reply<F: Future<Output = Result<ConfirmationEvidence>>>(
    deadline: Instant,
    mut observe: impl FnMut() -> F,
) -> Result<ConfirmationEvidence> {
    // None until an observation completes: only a wait that looked and saw
    // no wake may say that nobody was heard.
    let mut heard = None;
    loop {
        let observed = match bounded(deadline, observe()).await {
            Err(Failure("setup_timeout")) if heard == Some(false) => return Err(UNHEARD),
            observed => observed?,
        };
        heard = Some(heard == Some(true) || observed.detected);
        if observed.complete() {
            return Ok(observed);
        }
        tokio::time::sleep_until((Instant::now() + Duration::from_millis(250)).min(deadline)).await;
    }
}

fn observe_reply(mut observed: ConfirmationEvidence, projection: &str) -> Result<ConfirmationEvidence> {
    let outcome = trace::outcome(projection)?;
    if observed.detected && observed.linked {
        match outcome {
            trace::Outcome::Pending => (),
            trace::Outcome::Played => observed.playback = Playback::Played,
            trace::Outcome::Failed(error) => return Err(error),
        }
    }
    Ok(observed)
}

fn cursors(output: &str, count: usize) -> Result<Vec<String>> {
    let lines: Vec<_> = output.split_inclusive('\n').collect();
    if lines.len() != count || !lines.iter().all(|line| valid_cursor(line)) {
        return Err(Failure("setup_wake_unavailable"));
    }
    Ok(lines.into_iter().map(|line| line.trim_end().to_owned()).collect())
}

fn evidence(output: &str) -> Result<ConfirmationEvidence> {
    let (wake, run) = output.rsplit_once("run=").ok_or(Failure("setup_wake_unavailable"))?;
    let (detected, linked) = match wake {
        "wake=pending\nlink=pending\n" => (false, false),
        "wake=confirmed\nlink=pending\n" => (true, false),
        "wake=confirmed\nlink=connected\n" => (true, true),
        _ => return Err(Failure("setup_wake_unavailable")),
    };
    let run_started = match run {
        "started\n" => true,
        "pending\n" => false,
        _ => return Err(Failure("setup_wake_unavailable")),
    };
    Ok(ConfirmationEvidence {
        detected,
        linked,
        run_started,
        playback: Playback::Pending,
    })
}

#[cfg(test)]
mod tests;
