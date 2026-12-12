//! When the view sends (owner, 2026-12-08): the newest frame once every
//! interval, whatever the user's speech. A tick that finds no new frame lets
//! the next one go as soon as the app sends it, so the view follows the app's
//! own one-a-second cadence instead of skipping to every other second.
//!
//! From the end of the user's speech until the reply to it starts
//! (`Look::Answering`), a due send waits, at most `ANSWER_WAIT`: the server
//! fixes a reply's input when it creates the reply, so a frame sent in that
//! gap would be the newest item the reply reads. Once the reply started the
//! waiting frame goes at once. Pure: the caller passes the time.
use super::Look;
use std::time::Duration;
use tokio::time::Instant;

/// The longest a send waits for the reply to the user's speech to start; the
/// server creates it right after the speech's commit, so this only bounds a
/// reply that never came.
pub(super) const ANSWER_WAIT: Duration = Duration::from_secs(1);

pub(super) struct Pace {
    interval: Duration,
    next: Instant,
    /// Until when a due send waits for the reply to start; once per answer.
    hold: Option<Instant>,
    /// A send came due during the hold.
    held: bool,
    /// The last tick sent nothing: the next new frame goes at once.
    want: bool,
}

impl Pace {
    pub(super) fn new(interval: Duration, now: Instant, look: Look) -> Self {
        Self {
            interval,
            next: now,
            hold: (look == Look::Answering).then(|| now + ANSWER_WAIT),
            held: false,
            want: true,
        }
    }

    /// When the next send is due.
    pub(super) fn next(&self) -> Instant {
        self.next
    }

    /// Whether a new frame from the app is due at once.
    pub(super) fn wants_frame(&self) -> bool {
        self.want
    }

    /// The app sent a new frame while one was wanted.
    pub(super) fn frame(&mut self, now: Instant) {
        self.next = self.next.min(now);
    }

    /// The look changed: the user's speech ended (hold) or its reply started.
    pub(super) fn look(&mut self, was: Look, look: Look, now: Instant) {
        if look == Look::Answering && was != Look::Answering {
            self.hold = Some(now + ANSWER_WAIT);
        } else if was == Look::Answering && look != Look::Answering {
            self.hold = None;
            if std::mem::take(&mut self.held) {
                self.next = now;
            }
        }
    }

    /// The due time came: whether to send now. A send due during the hold
    /// waits for the reply's start or the hold's bound instead.
    pub(super) fn tick(&mut self, now: Instant) -> bool {
        if let Some(until) = self.hold {
            if now < until {
                self.held = true;
                self.next = until;
                return false;
            }
            self.hold = None;
        }
        self.held = false;
        self.next = now + self.interval;
        true
    }

    /// Whether that tick sent a frame; without one, the next new frame goes at once.
    pub(super) fn sent(&mut self, sent: bool) {
        self.want = !sent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T1: a steady second whatever the speech, and a new frame after an
    /// empty tick goes at once.
    #[test]
    fn t1_pace_sends_every_second_and_the_next_frame_after_an_empty_tick() {
        let begun = Instant::now();
        let at = |ms: u64| begun + Duration::from_millis(ms);
        let mut pace = Pace::new(Duration::from_secs(1), begun, Look::Listening);
        assert!(pace.tick(begun));
        pace.sent(false);
        assert!(pace.wants_frame());
        pace.frame(at(300));
        assert_eq!(pace.next(), at(300), "the first frame goes as it comes");
        assert!(pace.tick(at(300)));
        pace.sent(true);
        assert!(!pace.wants_frame());
        assert_eq!(pace.next(), at(1_300));
        // Speaking changes nothing.
        pace.look(Look::Listening, Look::Listening, at(400));
        assert_eq!(pace.next(), at(1_300));
    }

    /// T1: a send due between the speech's end and its reply's start waits
    /// for that start, or for `ANSWER_WAIT` once.
    #[test]
    fn t1_pace_waits_only_for_the_reply_to_start() {
        let begun = Instant::now();
        let at = |ms: u64| begun + Duration::from_millis(ms);
        let mut pace = Pace::new(Duration::from_secs(1), begun, Look::Listening);
        assert!(pace.tick(at(300)));
        // The speech ends at 1.2 s; its reply starts at 1.5 s.
        pace.look(Look::Listening, Look::Answering, at(1_200));
        assert!(!pace.tick(at(1_300)));
        assert_eq!(pace.next(), at(1_200) + ANSWER_WAIT);
        pace.look(Look::Answering, Look::Listening, at(1_500));
        assert_eq!(pace.next(), at(1_500), "the held frame goes as the reply starts");
        assert!(pace.tick(at(1_500)));
        assert_eq!(pace.next(), at(2_500));
        // A reply that never starts holds the send for `ANSWER_WAIT` once.
        pace.look(Look::Listening, Look::Answering, at(2_000));
        assert!(!pace.tick(at(2_500)));
        assert!(pace.tick(at(2_000) + ANSWER_WAIT));
        assert_eq!(pace.next(), at(4_000));
        assert!(pace.tick(at(4_000)), "still answering, no second hold");
        // A hold with nothing due moves nothing when the reply starts.
        pace.look(Look::Answering, Look::Listening, at(4_100));
        pace.look(Look::Listening, Look::Answering, at(4_200));
        pace.look(Look::Answering, Look::Listening, at(4_300));
        assert_eq!(pace.next(), at(5_000));
    }
}
