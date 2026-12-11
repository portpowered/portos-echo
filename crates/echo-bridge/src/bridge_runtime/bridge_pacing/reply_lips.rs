//! Nonwaiting adapter for the screen's existing mouth-sample contract.
use echo_core_api::{PacerLipBatch, PacerVowel};
use echo_screen_contract::mouth::{MouthSample, MouthVowel};
use echo_screen_server::MouthSender;
use std::sync::Mutex;
use std::time::Duration;

/// A quiet stretch at least this long before the mouth opens again makes
/// the opening a new word, such as each number of a count.
const WORD_GAP_MS: u64 = 250;

/// Where batches go. Neither call may wait.
pub(crate) trait LipSink: Send {
    /// Some screen asked for lip sync; none when that is unknown this instant.
    fn wanted(&self) -> Option<bool>;
    /// How many screens took the batch.
    fn send(&self, sent_ms: u64, samples: &[MouthSample]) -> usize;
}

impl LipSink for MouthSender {
    fn wanted(&self) -> Option<bool> {
        MouthSender::wanted(self)
    }

    fn send(&self, sent_ms: u64, samples: &[MouthSample]) -> usize {
        self.send_samples(sent_ms, samples)
    }
}

/// The screen's mouth samples, counting her words on the way for faces
/// that follow her voice (`show_emotion` `steps`). A word starts when the
/// mouth opens after [`WORD_GAP_MS`] closed, on the playout clock; the
/// samples, and so the count, run ahead of the audio by the mouth delay.
pub(crate) struct Spoken<S> {
    sink: S,
    presentation: crate::bridge_mcp::bridge_presentation::Presentation,
    /// When the mouth was last open.
    open_at: Mutex<Option<u64>>,
}

impl<S> Spoken<S> {
    pub(crate) fn new(sink: S, presentation: crate::bridge_mcp::bridge_presentation::Presentation) -> Self {
        Self {
            sink,
            presentation,
            open_at: Mutex::new(None),
        }
    }
}

impl<S: LipSink> LipSink for Spoken<S> {
    fn wanted(&self) -> Option<bool> {
        self.sink.wanted()
    }

    fn send(&self, sent_ms: u64, samples: &[MouthSample]) -> usize {
        if let Ok(mut open_at) = self.open_at.lock() {
            for sample in samples.iter().filter(|sample| sample.open > 0) {
                // A clock that went back is a new reply's.
                if open_at.is_none_or(|at| sample.at_ms < at || sample.at_ms - at >= WORD_GAP_MS) {
                    self.presentation.spoke();
                }
                *open_at = Some(sample.at_ms);
            }
        }
        self.sink.send(sent_ms, samples)
    }
}

pub(crate) struct Lips {
    sink: Box<dyn LipSink>,
    delay: Duration,
}

impl Lips {
    pub(crate) fn new(sink: Box<dyn LipSink>, delay: Duration) -> Self {
        Self { sink, delay }
    }

    pub(crate) fn delay(&self) -> Duration {
        self.delay
    }

    pub(crate) fn wanted(&self) -> Option<bool> {
        self.sink.wanted()
    }

    pub(crate) fn send(&self, batch: &PacerLipBatch) -> bool {
        let mut samples = [MouthSample {
            at_ms: 0,
            open: 0,
            vowel: MouthVowel::None,
        }; 5];
        let mut len = 0;
        for sample in batch.samples.iter().flatten() {
            samples[len] = MouthSample {
                at_ms: sample.at_ms,
                open: sample.open,
                vowel: match sample.vowel {
                    PacerVowel::None => MouthVowel::None,
                    PacerVowel::A => MouthVowel::A,
                    PacerVowel::I => MouthVowel::I,
                    PacerVowel::U => MouthVowel::U,
                    PacerVowel::E => MouthVowel::E,
                    PacerVowel::O => MouthVowel::O,
                },
            };
            len += 1;
        }
        self.sink.send(batch.sent_ms, &samples[..len]) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_mcp::bridge_presentation::Presentation;

    struct Count;

    impl LipSink for Count {
        fn wanted(&self) -> Option<bool> {
            Some(true)
        }

        fn send(&self, _: u64, samples: &[MouthSample]) -> usize {
            samples.len()
        }
    }

    fn sample(at_ms: u64, open: u8) -> MouthSample {
        MouthSample {
            at_ms,
            open,
            vowel: MouthVowel::A,
        }
    }

    #[test]
    fn t1_a_word_starts_when_the_mouth_opens_after_a_pause() {
        let presentation = Presentation::new(None);
        let words = presentation.voice();
        let spoken = Spoken::new(Count, presentation);
        // "One": 0-80 ms, a breath at 100 (open 0), then 120 ms on: one word.
        assert_eq!(
            spoken.send(0, &[sample(0, 40), sample(40, 60), sample(80, 30), sample(100, 0)]),
            4
        );
        spoken.send(120, &[sample(120, 20)]);
        assert_eq!(*words.borrow(), 1);
        // "two" 249 ms after the last opening is the same word; 250 ms is a new one.
        spoken.send(369, &[sample(369, 50)]);
        assert_eq!(*words.borrow(), 1);
        spoken.send(619, &[sample(619, 50)]);
        assert_eq!(*words.borrow(), 2);
        // A new reply's clock starts over: a new word.
        spoken.send(0, &[sample(10, 50)]);
        assert_eq!(*words.borrow(), 3);
    }
}
