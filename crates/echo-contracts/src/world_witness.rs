//! The private World result a loopback bridge publishes for the scenario harness (echo-lab).
//!
//! echo-bridge writes one `Report` per bridge generation into the directory named by
//! `DIRECTORY_ENV`; echo-lab reads it back and accepts only the fixed diagnostics below.
use serde::{Deserialize, Serialize};

pub const DIRECTORY_ENV: &str = "ECHO_LAB_WORLD_CHECK_DIR";
pub const SEED_ENV: &str = "ECHO_LAB_WORLD_SEED";
pub const TRACE_TICK_ENV: &str = "ECHO_LAB_TRACE_TICK";
pub const REPORT_FILE: &str = "world-check.json";

/// A report whose status, snapshot and diff disagree, or whose diff is not a fixed diagnostic.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid World report")]
pub struct InvalidReport;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    status: Status,
    snapshot: Snapshot,
    #[serde(deserialize_with = "Option::deserialize")]
    diff: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pass,
    Fail,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub device: Device,
    pub trace: Trace,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub connected: Flag,
    pub registered: Flag,
    pub run_open: Flag,
    pub capture_open: Flag,
    pub mic_muted: bool,
    pub mute_latched: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub speaker_volume: Option<u8>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub speaker_muted: Option<bool>,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct Flag(pub bool);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    pub pending_rows: usize,
    pub writer_failed: bool,
}

const CAPTURE: &str = "device.capture_open: expected false, actual true";
const VOLUME: &str = "device.speaker_volume: expected 0..=100, actual out of range";
const DEADLINE: &str = "trace.deadline: expected present exactly while rows are pending, actual inconsistent";
const RUN: &str = "device.run_open: expected false, actual true";
const LINK: &str = "device.connected: expected false, actual true";
const ROWS: &str = "trace.pending_rows: expected 0, actual nonzero";
const WRITER: &str = "trace.writer_failed: expected false, actual true";
const PACER_DEPTH: &str = "pacer.reply_depth: expected 0..=128, actual out of range";
const SESSION_CLOSING: &str = "session.idle_deadline: expected absent while closing, actual present";
const SESSION_IDLE_DEADLINE: &str = "session.idle_deadline: expected absent without active run, actual present";
const PACER_QUIESCENT: &str = "pacer.quiescent: expected true, actual false";
const CALL_RECEIVE_CLOSED: &str = "call.receive_state: expected no reset after close, actual reset pending";
const CALL_UPLINK_DEPTH: &str = "call.uplink_depth: expected at most 1500 frames, actual backlog exceeds capacity";
const CALL_UPLINK_OWNER: &str =
    "call.uplink_owner: expected an active run owns each pending frame and offer, actual unowned backlog or offer";

impl Report {
    /// The first failure wins: the World `violation` (rendered `field: expected E, actual A`),
    /// then a pacer that is not quiescent, then a terminal snapshot failure.
    #[must_use]
    pub fn new(snapshot: Snapshot, violation: Option<String>, pacer_quiescent: bool) -> Self {
        let failure = violation
            .or_else(|| (!pacer_quiescent).then(|| PACER_QUIESCENT.to_owned()))
            .or_else(|| snapshot.terminal_failure().map(str::to_owned));
        Self {
            status: if failure.is_none() { Status::Pass } else { Status::Fail },
            snapshot,
            diff: failure,
        }
    }

    /// Returns a fixed safe diff only for a valid failed report.
    /// # Errors
    /// Inconsistent status, snapshot or unrecognized diagnostic.
    pub fn verdict(&self) -> Result<Option<&'static str>, InvalidReport> {
        match (&self.status, self.diff.as_deref()) {
            (Status::Pass, None) if self.snapshot.terminal_failure().is_none() => Ok(None),
            (Status::Fail, Some(diff)) => [
                CAPTURE,
                VOLUME,
                DEADLINE,
                RUN,
                LINK,
                ROWS,
                WRITER,
                PACER_DEPTH,
                PACER_QUIESCENT,
                SESSION_CLOSING,
                SESSION_IDLE_DEADLINE,
                CALL_RECEIVE_CLOSED,
                CALL_UPLINK_DEPTH,
                CALL_UPLINK_OWNER,
            ]
            .into_iter()
            .find(|known| *known == diff)
            .map(Some)
            .ok_or(InvalidReport),
            _ => Err(InvalidReport),
        }
    }
}

impl Snapshot {
    fn terminal_failure(&self) -> Option<&'static str> {
        [
            (self.device.capture_open.0, CAPTURE),
            (self.device.speaker_volume.is_some_and(|volume| volume > 100), VOLUME),
            (self.device.run_open.0, RUN),
            (self.device.connected.0 || self.device.registered.0, LINK),
            (self.trace.pending_rows != 0, ROWS),
            (self.trace.writer_failed, WRITER),
        ]
        .into_iter()
        .find_map(|(failed, diff)| failed.then_some(diff))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed() -> Snapshot {
        Snapshot {
            device: Device {
                connected: Flag(false),
                registered: Flag(false),
                run_open: Flag(false),
                capture_open: Flag(false),
                mic_muted: false,
                mute_latched: false,
                speaker_volume: None,
                speaker_muted: None,
            },
            trace: Trace {
                pending_rows: 0,
                writer_failed: false,
            },
        }
    }

    #[test]
    fn pacer_world_report_accepts_only_fixed_diagnostics() {
        let mut report = Report::new(closed(), None, true);
        assert_eq!(report.verdict().unwrap(), None);
        assert_eq!(
            Report::new(closed(), None, false).verdict().unwrap(),
            Some(PACER_QUIESCENT)
        );
        report.status = Status::Fail;
        for diff in [PACER_DEPTH, PACER_QUIESCENT] {
            report.diff = Some(diff.to_owned());
            assert_eq!(report.verdict().unwrap(), Some(diff));
        }
        report.diff = Some(format!("{PACER_DEPTH} 129"));
        assert_eq!(report.verdict().err(), Some(InvalidReport));
    }

    #[test]
    fn report_wire_shape_is_unchanged() {
        let mut snapshot = closed();
        snapshot.device.run_open = Flag(true);
        snapshot.device.speaker_volume = Some(40);
        let report = Report::new(snapshot, None, true);
        let wire = serde_json::json!({
            "status": "fail",
            "snapshot": {
                "device": {
                    "connected": false, "registered": false, "run_open": true, "capture_open": false,
                    "mic_muted": false, "mute_latched": false, "speaker_volume": 40, "speaker_muted": null
                },
                "trace": {"pending_rows": 0, "writer_failed": false}
            },
            "diff": RUN
        });
        assert_eq!(serde_json::to_value(&report).unwrap(), wire);
        let decoded: Report = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded.verdict().unwrap(), Some(RUN));
    }
}
