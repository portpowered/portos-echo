//! When caption events show. Over Realtime the transcript runs seconds ahead
//! of the voice, so an event's place in the audio is estimated: its
//! utterance's first audio frame plus the characters before it at the
//! speaking rate. Each event then stays up at least its reading time.
//! Reading speeds and display limits follow the Netflix Timed Text Style
//! Guide (5/6 s to 7 s an event; 17 characters a second in Latin scripts, 9
//! in Chinese, 12 in Korean).
use super::chunk::Script;
use super::duration_ms;
use crate::bridge_presentation::Face;
use echo_sub_pacer::Position;
use std::time::Duration;
use tokio::time::Instant;

/// A reply frame of audio.
pub const FRAME_MS: u64 = 20;
/// An event may show this long before its audio is estimated to start.
pub(super) const EARLY_MS: u64 = 300;
/// The least and most an event stays up.
pub(super) const MIN_SHOW: Duration = Duration::from_millis(833);
pub(super) const MAX_SHOW: Duration = Duration::from_secs(7);
/// An utterance teaches its speaking rate only when it is this long.
const LEARN_MS: u64 = 1500;
const LEARN_CHARS: u64 = 20;

impl Script {
    /// Characters a second a viewer reads. Netflix's Japanese guide asks for
    /// 4, written for condensed translations; captions here are the voice's
    /// own words, said at about 7.5 a second, so 4 would leave every other
    /// event unread. 8 keeps the text with the voice.
    fn reading_cps(self) -> u64 {
        match self {
            Self::Latin => 17,
            Self::Chinese => 9,
            Self::Japanese => 8,
            Self::Korean => 12,
        }
    }

    /// Milliseconds a character takes to say before any reply teaches the
    /// rate: about 15 characters a second in Latin scripts (165 words a
    /// minute), 5 in Chinese, 7.5 in Japanese and 7 in Korean.
    fn speaking_ms(self) -> u64 {
        match self {
            Self::Latin => 67,
            Self::Chinese => 200,
            Self::Japanese => 133,
            Self::Korean => 143,
        }
    }
}

/// How long an event of `chars` characters stays up at least.
pub(super) fn reading(script: Script, chars: u64) -> Duration {
    let ms = chars.saturating_mul(1000) / script.reading_cps();
    Duration::from_millis(ms).clamp(MIN_SHOW, MAX_SHOW)
}

/// Speaking rates, milliseconds a character, learned from finished
/// utterances and kept within half and twice the default.
pub(super) struct Rates([u64; Script::ALL.len()]);

impl Default for Rates {
    fn default() -> Self {
        Self(Script::ALL.map(Script::speaking_ms))
    }
}

impl Rates {
    pub(super) fn ms(&self, script: Script) -> u64 {
        self.0[script.index()]
    }

    /// Move 30% of the way to what an utterance of `chars` characters in one
    /// script, said over `audio_ms`, measured.
    fn learn(&mut self, script: Script, chars: u64, audio_ms: u64) {
        if chars < LEARN_CHARS || audio_ms < LEARN_MS {
            return;
        }
        let default = script.speaking_ms();
        let measured = (audio_ms / chars).clamp(default / 2, default * 2);
        let rate = &mut self.0[script.index()];
        *rate = (*rate * 7 + measured * 3) / 10;
    }
}

/// Where the utterance being cut stands in its audio.
#[derive(Default)]
pub(super) struct Utterance {
    /// Reply frames received before its first words came.
    onset: Option<u64>,
    /// The speaking time of the events cut so far.
    spent_ms: u64,
    chars: u64,
    /// Its first script, and whether it mixes others in.
    script: Option<Script>,
    mixed: bool,
}

impl Utterance {
    pub(super) fn begin(&mut self, anchor: u64) {
        self.onset.get_or_insert(anchor);
    }

    /// The frame where an event of `text` starts; the utterance moves past it.
    pub(super) fn place(&mut self, rates: &Rates, text: &str, script: Script) -> u64 {
        let start = self.onset.unwrap_or(0) + self.spent_ms / FRAME_MS;
        // The space or pause before the next event counts as one character.
        let chars = u64::try_from(text.chars().count()).unwrap_or(u64::MAX) + 1;
        self.spent_ms += chars * rates.ms(script);
        self.chars += chars;
        self.mixed |= *self.script.get_or_insert(script) != script;
        start
    }

    /// The utterance's audio is all handed at `handed` frames: one in a
    /// single script teaches its rate.
    pub(super) fn learn(&self, rates: &mut Rates, handed: u64) {
        if let (Some(onset), Some(script), false) = (self.onset, self.script, self.mixed) {
            let audio_ms = handed.saturating_sub(onset) * FRAME_MS;
            rates.learn(script, self.chars, audio_ms);
        }
    }
}

/// An event waiting to show.
pub(super) struct Block {
    pub(super) text: String,
    pub(super) script: Script,
    /// The frame its audio is estimated to start at.
    pub(super) start: u64,
    /// The face its words were said under.
    pub(super) face: Face,
    /// Its utterance's audio is all handed: it is due whatever the estimate.
    pub(super) ended: bool,
}

impl Block {
    /// Due once the frame being heard reaches its start, less the early allowance.
    pub(super) fn due(&self, hearing: u64) -> bool {
        self.ended || self.start <= hearing + EARLY_MS / FRAME_MS
    }

    /// Its audio is being heard, or all its utterance's audio was handed.
    pub(super) fn started(&self, hearing: u64) -> bool {
        self.ended || self.start <= hearing
    }

    /// `next` can join it: the same script, and the two fit one event.
    pub(super) fn fits(&self, next: &Self) -> bool {
        let chars = self.text.chars().count() + usize::from(self.script.spaced()) + next.text.chars().count();
        next.script == self.script && chars <= self.script.event_chars()
    }

    pub(super) fn join(&mut self, next: &Self) {
        if self.script.spaced() {
            self.text.push(' ');
        }
        self.text.push_str(&next.text);
        self.ended = next.ended;
    }
}

/// Where the reply audio stands, on the lip-sync clock.
impl<S> super::Strip<S> {
    /// When `block` falls due as the audio already handed plays out; none
    /// if only audio still to come can bring it.
    pub(super) fn due_at(&self, block: &Block) -> Option<Instant> {
        let Position { handed, sent_ms, .. } = self.audio.position;
        let at = self.audio.at?;
        if block.ended {
            return Some(at);
        }
        if block.start > handed + EARLY_MS / FRAME_MS {
            return None;
        }
        let due_ms = self.heard_ms(block.start).saturating_sub(EARLY_MS);
        Some(at + Duration::from_millis(due_ms.saturating_sub(sent_ms)))
    }

    /// The frame being heard at `now`.
    pub(super) fn hearing(&self, now: Instant) -> u64 {
        self.audio.hearing(now)
    }

    /// When the frame `start` is heard, on the lip-sync clock.
    pub(super) fn heard_ms(&self, start: u64) -> u64 {
        self.audio.heard_ms(start)
    }

    /// Now on the lip-sync clock, from the last hand-off.
    pub(super) fn clock(&self, now: Instant) -> u64 {
        self.audio.clock(now)
    }
}

/// The playout clock captions keep, also read by faces from her words.
impl super::Audio {
    /// The frame being heard at `now`: the last hand-off, less what is still
    /// ahead of the ear. The pacer may hand audio well ahead of its sound.
    #[must_use]
    pub fn hearing(&self, now: Instant) -> u64 {
        let Position { handed, heard_ms, .. } = self.position;
        handed.saturating_sub(heard_ms.saturating_sub(self.clock(now)) / FRAME_MS)
    }

    /// When the frame `start` is heard, on the lip-sync clock.
    #[must_use]
    pub fn heard_ms(&self, start: u64) -> u64 {
        let Position { handed, heard_ms, .. } = self.position;
        let ahead = i64::try_from(start).unwrap_or(i64::MAX) - i64::try_from(handed).unwrap_or(i64::MAX);
        let heard = i64::try_from(heard_ms).unwrap_or(i64::MAX);
        u64::try_from(heard.saturating_add(ahead.saturating_mul(FRAME_MS.cast_signed()))).unwrap_or(0)
    }

    /// Now on the lip-sync clock, from the last hand-off.
    #[must_use]
    pub fn clock(&self, now: Instant) -> u64 {
        let since = self.at.map_or(0, |at| duration_ms(now.saturating_duration_since(at)));
        self.position.sent_ms.saturating_add(since)
    }

    /// When the frame `start`, already handed, is heard; none before any
    /// hand-off or while only audio still to come can bring it.
    #[must_use]
    pub fn heard_at(&self, start: u64) -> Option<Instant> {
        let at = self.at?;
        if start > self.position.handed {
            return None;
        }
        let due_ms = self.heard_ms(start).saturating_sub(self.position.sent_ms);
        Some(at + Duration::from_millis(due_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_time_is_bounded_and_follows_each_scripts_speed() {
        assert_eq!(reading(Script::Latin, 5), MIN_SHOW);
        assert_eq!(reading(Script::Latin, 84), Duration::from_millis(4941));
        assert_eq!(reading(Script::Chinese, 32), Duration::from_millis(3555));
        assert_eq!(reading(Script::Japanese, 26), Duration::from_millis(3250));
        assert_eq!(reading(Script::Latin, 1000), MAX_SHOW);
    }

    #[test]
    fn a_long_single_script_utterance_teaches_its_rate_within_bounds() {
        let mut rates = Rates::default();
        let mut utterance = Utterance::default();
        utterance.begin(100);
        // 59 characters and a pause, said over 5 s: 83 ms a character.
        assert_eq!(utterance.place(&rates, &"a".repeat(59), Script::Latin), 100);
        utterance.learn(&mut rates, 350);
        assert_eq!(rates.ms(Script::Latin), (67 * 7 + 83 * 3) / 10);
        // Mixed scripts, or too short, teach nothing.
        let mut mixed = Utterance::default();
        mixed.begin(0);
        mixed.place(&rates, &"a".repeat(30), Script::Latin);
        mixed.place(&rates, &"日".repeat(30), Script::Chinese);
        mixed.learn(&mut rates, 1000);
        assert_eq!(rates.ms(Script::Chinese), 200);
        rates.learn(Script::Korean, 19, 10_000);
        rates.learn(Script::Korean, 100, 1000);
        assert_eq!(rates.ms(Script::Korean), 143);
        // A wild measure moves the rate at most to twice the default.
        rates.learn(Script::Japanese, 20, 1_000_000);
        assert_eq!(rates.ms(Script::Japanese), (133 * 7 + 266 * 3) / 10);
    }
}
