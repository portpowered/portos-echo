//! How many frames a second the camera's encoder is asked for: fewer when the
//! track's queue overflows, more again after a quiet spell. Pure: no clock.
use std::time::Duration;
use tokio::time::Instant;

/// The encoder's rates below the configured one.
const STEPS: [u8; 3] = [30, 15, 5];
/// How long the track must keep up before the rate goes up a step.
pub(super) const QUIET_SPELL: Duration = Duration::from_secs(30);

pub(super) struct Rate {
    max: u8,
    now: u8,
    /// The last overflow or step.
    since: Instant,
}

impl Rate {
    pub(super) fn new(max: u8, at: Instant) -> Self {
        Self {
            max,
            now: max,
            since: at,
        }
    }

    pub(super) fn now(&self) -> u8 {
        self.now
    }

    /// Whether the rate is below the configured one.
    pub(super) fn lowered(&self) -> bool {
        self.now < self.max
    }

    /// When a lowered rate may go up.
    pub(super) fn due(&self) -> Instant {
        self.since + QUIET_SPELL
    }

    /// The quiet spell starts again at `at`.
    pub(super) fn restart(&mut self, at: Instant) {
        self.since = at;
    }

    pub(super) fn set(&mut self, fps: u8) {
        self.now = fps;
    }

    pub(super) fn lower(&self) -> Option<u8> {
        STEPS.into_iter().find(|step| *step < self.now)
    }

    pub(super) fn higher(&self) -> Option<u8> {
        let step = STEPS.into_iter().rev().find(|step| *step > self.now);
        self.lowered().then(|| step.unwrap_or(self.max).min(self.max))
    }
}
