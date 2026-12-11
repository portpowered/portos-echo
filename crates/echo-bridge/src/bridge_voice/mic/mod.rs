//! Run-local PCM tap. Subscriptions only poll completed capture frames.
use echo_media::PcmFrame;
use std::sync::{
    Arc, Mutex, PoisonError, Weak,
    atomic::{AtomicBool, AtomicI16, AtomicU64, Ordering::SeqCst},
};

const CAPACITY: u64 = 50;
// Stage the next frame outside the committed window. A reader can copy a
// retained frame while the producer is midway through writing the next one.
const SLOTS: u64 = CAPACITY + 1;

#[derive(Default)]
pub(crate) struct MicTap {
    // The first subscriber allocates the ring and the last one frees its PCM.
    // Capture has exclusive access to the tap, so only subscribe takes a lock.
    ring: Mutex<Weak<Ring>>,
    #[cfg(test)]
    pub(crate) publish_calls: usize,
}

impl MicTap {
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the private tap consumer lands in a later lane")
    )]
    pub(crate) fn subscribe(&self) -> MicSub {
        let mut weak = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let ring = weak.upgrade().unwrap_or_else(|| {
            let ring = Arc::new(Ring::new());
            *weak = Arc::downgrade(&ring);
            ring
        });
        let next = ring.published.load(SeqCst);
        MicSub { ring, next, dropped: 0 }
    }

    pub(crate) fn has_subscriber(&mut self) -> bool {
        self.ring().strong_count() != 0
    }

    pub(crate) fn publish(&mut self, frame: &PcmFrame) {
        #[cfg(test)]
        {
            self.publish_calls += 1;
        }
        if let Some(ring) = self.ring().upgrade() {
            ring.publish(frame);
        }
    }

    fn ring(&mut self) -> &Weak<Ring> {
        self.ring.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for MicTap {
    fn drop(&mut self) {
        if let Some(ring) = self.ring().upgrade() {
            // A reader copying a slot during the wipe will see closure before returning it.
            ring.closed.store(true, SeqCst);
            for sample in ring.frames.iter().flatten() {
                sample.store(0, SeqCst);
            }
        }
    }
}

struct Ring {
    frames: Box<[[AtomicI16; 320]]>,
    published: AtomicU64,
    closed: AtomicBool,
}

impl Ring {
    fn new() -> Self {
        Self {
            frames: (0..SLOTS).map(|_| std::array::from_fn(|_| AtomicI16::new(0))).collect(),
            published: AtomicU64::new(0),
            closed: AtomicBool::new(false),
        }
    }

    fn slot(&self, sequence: u64) -> &[AtomicI16; 320] {
        &self.frames[usize::try_from(sequence % SLOTS).unwrap_or_default()]
    }

    // The tap is the sole writer. Keeping the sample operations and commit
    // counter in one atomic order lets a reader validate its entire copy.
    fn publish(&self, frame: &PcmFrame) {
        let sequence = self.published.load(SeqCst);
        for (slot, &sample) in self.slot(sequence).iter().zip(frame) {
            slot.store(sample, SeqCst);
        }
        self.published.store(sequence + 1, SeqCst);
    }
}

pub(crate) struct MicSub {
    ring: Arc<Ring>,
    next: u64,
    dropped: u64,
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the private tap consumer lands in a later lane")
)]
impl MicSub {
    pub(crate) fn try_recv(&mut self) -> Option<PcmFrame> {
        loop {
            let end = self.ring.published.load(SeqCst);
            if self.ring.closed.load(SeqCst) || self.next == end {
                return None;
            }
            let skipped = self.skipped(end);
            self.next += skipped;
            self.dropped += skipped;

            let slot = self.ring.slot(self.next);
            let frame = std::array::from_fn(|i| slot[i].load(SeqCst));
            // Only a frame evicted during the copy can have been overwritten.
            // Retry from the current window without holding up the producer.
            if self.skipped(self.ring.published.load(SeqCst)) == 0 {
                if self.ring.closed.load(SeqCst) {
                    return None;
                }
                self.next += 1;
                return Some(frame);
            }
        }
    }

    pub(crate) fn dropped(&self) -> u64 {
        self.dropped + self.skipped(self.ring.published.load(SeqCst))
    }

    fn skipped(&self, end: u64) -> u64 {
        (end - self.next).saturating_sub(CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::{MicSub, MicTap, SLOTS, SeqCst};
    use std::io::Write;

    fn nonzero_samples(reader: &MicSub) -> usize {
        reader
            .ring
            .frames
            .iter()
            .flatten()
            .filter(|sample| sample.load(SeqCst) != 0)
            .count()
    }

    #[test]
    fn tap_close_clears_pcm_with_live_subscriber() {
        let mut tap = MicTap::default();
        let mut reader = tap.subscribe();
        for _ in 0..SLOTS {
            tap.publish(&[12; 320]);
        }
        let before = nonzero_samples(&reader);
        assert_eq!(before, 16_320);
        assert_eq!(reader.dropped(), 1);

        drop(tap);

        let readable = usize::from(reader.try_recv().is_some());
        let retained = nonzero_samples(&reader);
        writeln!(
            std::io::stdout().lock(),
            "MIC-BOUNDARY before_close_nonzero_samples={before} after_close_readable_frames={readable} after_close_nonzero_samples={retained}"
        )
        .unwrap();
        assert_eq!((readable, retained, reader.dropped()), (0, 0, 1));
    }
}
