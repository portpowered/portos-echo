//! Her spoken words, counted from the screen's mouth samples for faces
//! that follow her voice (`show_emotion` `steps`).
use super::reply_lips::LipSink;
use crate::bridge_mcp::bridge_presentation::Presentation;
use echo_screen_contract::mouth::MouthSample;
use std::sync::Mutex;

/// A quiet stretch at least this long before the mouth opens again makes
/// the opening a new word, such as each number of a count.
const WORD_GAP_MS: u64 = 250;

/// The screen's mouth samples, counting her words on the way for faces
/// that follow her voice (`show_emotion` `steps`). A word starts when the
/// mouth opens after [`WORD_GAP_MS`] closed, on the playout clock; the
/// samples, and so the count, run ahead of the audio by the mouth delay.
pub(crate) struct Spoken<S> {
    sink: S,
    presentation: Presentation,
    /// When the mouth was last open.
    open_at: Mutex<Option<u64>>,
}

impl<S> Spoken<S> {
    pub(crate) fn new(sink: S, presentation: Presentation) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;
    use echo_screen_contract::mouth::MouthVowel;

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
