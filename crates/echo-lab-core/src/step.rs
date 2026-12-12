//! The run vocabulary every driver shares: steps, the driver trait and the step loop.
use std::path::PathBuf;

use crate::run_report::{Artifacts, LinkCounts};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAction {
    Link,
    Approve,
    Refresh,
    Restart,
    Call,
    Replay,
    Probe,
    Unlink,
}

impl McpAction {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Approve => "approve",
            Self::Refresh => "refresh",
            Self::Restart => "restart",
            Self::Call => "call",
            Self::Replay => "replay",
            Self::Probe => "probe",
            Self::Unlink => "unlink",
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpControl {
    pub action: McpAction,
}

#[derive(Clone, Copy)]
pub enum EndpointAction {
    Start,
    End,
}

/// One step representation and dispatcher, shared by future drivers.
pub enum Step {
    SayFile(PathBuf),
    SayText(String),
    Speech(Vec<String>),
    Screen(PathBuf),
    Frame(String),
    Trace(Vec<serde_json::Value>),
    Ui(serde_json::Value),
    Press(String),
    Budget(String, f64),
    Restart { process: String, count: u64, say: PathBuf },
    LinkCounts(LinkCounts),
    Mcp(McpAction),
    Endpoint(EndpointAction),
    Inject,
    TraceAbsent(Vec<serde_json::Value>),
    Unsupported,
}

pub trait Driver {
    /// Runs one step.
    /// # Errors
    /// The step's effect or oracle failed.
    fn execute(
        &mut self,
        step: &Step,
        index: usize,
        next: Option<&Step>,
        artifacts: &mut Artifacts,
    ) -> Result<(), String>;
    /// Releases what the driver owns.
    /// # Errors
    /// Cleanup failed.
    fn close(&mut self, artifacts: &mut Artifacts) -> Result<(), String>;
}

/// Keeps the primary error first and appends the cleanup error.
/// # Errors
/// Either result failed.
pub fn combine(primary: Result<(), String>, cleanup: Result<(), String>) -> Result<(), String> {
    match (primary, cleanup) {
        (Err(primary), Err(cleanup)) => Err(format!("{primary}; {cleanup}")),
        (primary, cleanup) => primary.and(cleanup),
    }
}

/// Runs the steps in order, recording each step's events and check.
/// # Errors
/// A step failed, or an event could not be appended.
pub fn dispatch(driver: &mut dyn Driver, steps: &[Step], artifacts: &mut Artifacts) -> Result<(), String> {
    artifacts.event("run_started", None, None)?;
    for (index, step) in steps.iter().enumerate() {
        artifacts.event("step_started", Some(index), None)?;
        let result = match step {
            Step::LinkCounts(expected) => artifacts.expect_link_counts(index, expected),
            _ => driver.execute(step, index, steps.get(index + 1), artifacts),
        };
        let key = format!("step_{index}");
        artifacts
            .checks
            .insert(key.clone(), result.is_ok() && !artifacts.blocked.contains_key(&key));
        if let Err(message) = result {
            artifacts.event("step_failed", Some(index), Some(&message))?;
            return Err(if artifacts.sim {
                format!("step {index}: {message}")
            } else {
                message
            });
        }
        let blocked = artifacts.blocked.get(&key).cloned();
        artifacts.event(
            if blocked.is_some() {
                "step_blocked"
            } else {
                "step_completed"
            },
            Some(index),
            blocked.as_deref(),
        )?;
    }
    Ok(())
}
