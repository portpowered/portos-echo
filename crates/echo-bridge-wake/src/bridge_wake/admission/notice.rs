//! What a voice run reports to its observers: the admission hub projects these into the endpoint's
//! session state. Observations contain no provider bodies, SDP or credentials.
use echo_bridge_world::bridge_pacing::{Cut, ReplyQuality};
use echo_link::LinkEvent;
use std::time::Duration;

pub enum Notice {
    EarconPlayed(Duration),
    Device(LinkEvent<()>),
    Transcript {
        role: String,
        text: String,
        done: bool,
    },
    Thinking,
    /// Audible reply audio reached the Echo's speaker.
    ReplyStarted,
    /// The speaker went quiet: the mouth closes until audio resumes.
    ReplyPaused,
    ReplyPlayed,
    LoopMicOpened,
    /// A loop tick's reply settled and its capture did not open, and why.
    LoopMicSkipped(&'static str),
    /// A reply's wait lapsed and ends the run: which wait, the reply audio
    /// frames received since the reply began, and whether it had finished.
    WaitExpired {
        wait: &'static str,
        received: u64,
        finished: bool,
    },
    /// Per-reply counters while a persistent run retains capture.
    ReplySettled(Stats),
    SessionTool(Receipt),
    Mark(echo_core_api::SessionMark),
}

/// Payload-free projection of one settled session tool invocation.
pub struct Receipt {
    pub tool: &'static str,
    pub outcome: &'static str,
    pub deadline_ms: Option<u64>,
    pub capped: Option<bool>,
}

/// Observations contain no provider bodies, SDP or credentials.
pub enum SessionNotice {
    Connected,
    Started,
    Run(Notice),
    /// Capture EOF settled; this is independent of individual reply receipts.
    MicrophoneCompleted(Stats),
    /// One reply settled; capture and the run may remain active.
    ReplyCompleted(Stats),
    /// Explicit run end and capture EOF settled successfully.
    Completed(Stats),
}

/// Ready means authenticated device readiness, never media connectivity.
pub enum ServeNotice {
    Ready,
    Kill(bool),
    Listening,
    Probe,
    /// An idle probe returned a failure before the borrower left its wait.
    ProbeFailed,
    /// The run ended without a reply; the device was told and service continues.
    Unanswered {
        reason: &'static str,
    },
    Device(LinkEvent<()>),
    Session(SessionNotice),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub received_chunks: u64,
    pub dropped_chunks: u64,
    /// Unmuted device chunks no run took: a device microphone nobody hears.
    pub uncaptured_chunks: u64,
    pub microphone_chunks: u64,
    pub microphone_frames: u64,
    pub microphone_tail: usize,
    /// Speech evicted because the media sender stalled past the backlog bound.
    pub uplink_dropped: u64,
    pub reply_received: u64,
    pub reply_sent: u64,
    pub reply_dropped: u64,
    pub reply_ducked: u64,
    /// The settled reply's pacing and discard facts, boxed to keep notices small.
    pub quality: Box<ReplyQuality>,
    /// The barge-in that cut the settled reply.
    pub cut: Option<Box<Cut>>,
}
