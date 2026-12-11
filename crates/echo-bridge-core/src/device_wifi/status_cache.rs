//! Short-lived reuse of the last successful Wi-Fi status reply.
//!
//! The paired screen polls status about once a second to notice a 30 s outage.
//! On the Echo every uncached read starts an `app_process` ART VM, so one reply
//! answers the polls of the next few seconds. Join and forget clear it. Times
//! are monotonic readings from the clock boundary.
use std::time::Duration;

pub(super) const TTL: Duration = Duration::from_secs(5);

pub(super) struct StatusCache(Option<(Duration, Vec<u8>)>);

impl StatusCache {
    pub(super) const EMPTY: Self = Self(None);

    pub(super) fn get(&self, now: Duration) -> Option<Vec<u8>> {
        let (read, reply) = self.0.as_ref()?;
        (now.saturating_sub(*read) < TTL).then(|| reply.clone())
    }

    pub(super) fn store(&mut self, read: Duration, reply: Vec<u8>) {
        self.0 = Some((read, reply));
    }

    pub(super) fn clear(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reply_is_reused_until_ttl_or_clear() {
        let start = Duration::from_secs(100);
        let mut cache = StatusCache::EMPTY;
        assert_eq!(cache.get(start), None);
        cache.store(start, b"reply".to_vec());
        assert_eq!(cache.get(start).as_deref(), Some(&b"reply"[..]));
        assert_eq!(
            cache
                .get(start + TTL.saturating_sub(Duration::from_millis(1)))
                .as_deref(),
            Some(&b"reply"[..])
        );
        assert_eq!(cache.get(start + TTL), None);
        cache.clear();
        assert_eq!(cache.get(start), None);
    }
}
