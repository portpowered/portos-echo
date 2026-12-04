use std::time::Duration;

/// The retry schedule for consecutive failures: the first delay as given, then
/// each delay doubled (saturating) up to the cap. No jitter. A success resets
/// it to the first delay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    first: Duration,
    cap: Duration,
    next: Duration,
    failures: u32,
}

impl Backoff {
    #[must_use]
    pub const fn new(first: Duration, cap: Duration) -> Self {
        Self {
            first,
            cap,
            next: first,
            failures: 0,
        }
    }

    /// Count one failure and return the wait before its retry.
    pub fn next_delay(&mut self) -> Duration {
        let delay = self.next;
        self.next = delay.saturating_mul(2).min(self.cap);
        self.failures = self.failures.saturating_add(1);
        delay
    }

    /// Consecutive failures since the start or the last reset.
    #[must_use]
    pub const fn failures(&self) -> u32 {
        self.failures
    }

    /// A success: the next failure waits the first delay again.
    pub fn reset(&mut self) {
        self.next = self.first;
        self.failures = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delays(backoff: &mut Backoff, count: usize) -> Vec<Duration> {
        (0..count).map(|_| backoff.next_delay()).collect()
    }

    #[test]
    fn doubles_from_the_first_delay_to_the_cap_and_counts_failures() {
        let mut backoff = Backoff::new(Duration::from_millis(100), Duration::from_secs(2));
        let expected = [100, 200, 400, 800, 1600, 2000, 2000].map(Duration::from_millis);
        assert_eq!(delays(&mut backoff, 7), expected);
        assert_eq!(backoff.failures(), 7);
        backoff.reset();
        assert_eq!(
            (backoff.failures(), backoff.next_delay()),
            (0, Duration::from_millis(100))
        );
    }

    #[test]
    fn saturates_without_overflow() {
        let mut backoff = Backoff::new(Duration::from_secs(1), Duration::MAX);
        let last = delays(&mut backoff, 200).pop();
        assert_eq!(last, Some(Duration::MAX));
        let mut counted = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        counted.failures = u32::MAX;
        assert_eq!(counted.next_delay(), Duration::from_secs(1));
        assert_eq!(counted.failures(), u32::MAX);
    }

    #[test]
    fn a_first_delay_above_the_cap_is_kept_once() {
        let mut backoff = Backoff::new(Duration::from_secs(5), Duration::from_secs(2));
        assert_eq!(delays(&mut backoff, 3), [5, 2, 2].map(Duration::from_secs));
    }
}
