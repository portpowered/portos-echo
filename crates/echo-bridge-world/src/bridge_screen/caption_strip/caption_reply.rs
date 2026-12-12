//! One reply's counts for its `caption.reply` trace row: structure only,
//! never text.
use super::{LANGS, Reason};
use echo_screen_contract::caption::CaptionLang;
use serde_json::{Value, json};
use std::time::Duration;

/// Samples kept for each statistic.
const SAMPLES_MAX: usize = 1024;

/// One reply's counts for `caption.reply`.
#[derive(Default)]
pub(super) struct Reply {
    pub(super) lines: u32,
    pub(super) pieces: u32,
    pub(super) dropped: u64,
    /// Events left out: only past the strip's queue cap.
    pub(super) skipped: u32,
    /// Events that joined the one before them to catch up with the voice.
    pub(super) joined: u32,
    leads: Vec<u32>,
    /// Each event's time on screen, and its characters a second over it.
    shown: Vec<u32>,
    cps: Vec<u32>,
    /// How far after, or before, its audio's estimated start each event showed.
    behind: Vec<u32>,
    ahead: Vec<u32>,
    pub(super) taken: bool,
    /// The languages of the lines counted so far.
    langs: [bool; LANGS.len()],
    /// Lines counted so far that carried a reading.
    annotated: u32,
    pub(super) cleared: [bool; Reason::ALL.len()],
}

fn push(samples: &mut Vec<u32>, value: u128) {
    if samples.len() < SAMPLES_MAX {
        samples.push(u32::try_from(value).unwrap_or(u32::MAX));
    }
}

impl Reply {
    /// A piece reached the audio received with it, `lead` after it arrived.
    pub(super) fn lead(&mut self, lead: Duration) {
        push(&mut self.leads, lead.as_millis());
    }

    /// An event showed `behind` its audio's estimated start.
    pub(super) fn behind(&mut self, behind_ms: u64) {
        push(&mut self.behind, behind_ms.into());
    }

    /// An event showed `ahead` of its audio's estimated start.
    pub(super) fn ahead(&mut self, ahead_ms: u64) {
        push(&mut self.ahead, ahead_ms.into());
    }

    /// An event of `chars` characters left the screen after `shown`.
    pub(super) fn shown(&mut self, chars: u64, shown: Duration) {
        let ms = shown.as_millis().max(1);
        push(&mut self.shown, ms);
        push(&mut self.cps, (u128::from(chars) * 1000 + ms / 2) / ms);
    }

    pub(super) fn note(&mut self, lang: CaptionLang, ruby: bool) {
        self.lines += 1;
        if let Some(index) = LANGS.iter().position(|each| *each == lang) {
            self.langs[index] = true;
        }
        self.annotated += u32::from(ruby);
    }

    pub(super) fn row(mut self) -> Value {
        let cleared: Vec<_> = Reason::ALL
            .iter()
            .zip(self.cleared)
            .filter(|(_, cleared)| *cleared)
            .map(|(reason, _)| reason.name())
            .collect();
        let lang: Vec<CaptionLang> = LANGS
            .iter()
            .zip(self.langs)
            .filter(|(_, seen)| *seen)
            .map(|(lang, _)| *lang)
            .collect();
        let (lead, shown) = (spread(&mut self.leads), spread(&mut self.shown));
        let (cps, behind) = (spread(&mut self.cps), spread(&mut self.behind));
        let ahead = spread(&mut self.ahead);
        json!({
            "lines": self.lines,
            "pieces": self.pieces,
            "dropped": self.dropped,
            "skipped": self.skipped,
            "joined": self.joined,
            "annotated": self.annotated,
            "lang": lang,
            "lead_ms": {"p50": lead.1, "max": lead.2},
            "shown_ms": {"min": shown.0, "p50": shown.1, "max": shown.2},
            "cps": {"p50": cps.1, "max": cps.2},
            "behind_ms": {"p50": behind.1, "max": behind.2},
            "ahead_ms": {"p50": ahead.1, "max": ahead.2},
            "taken": self.taken,
            "cleared": cleared,
        })
    }
}

/// The least, median and most of `samples`, each 0 when there are none.
fn spread(samples: &mut [u32]) -> (u32, u32, u32) {
    samples.sort_unstable();
    let at = |index: usize| samples.get(index).copied().unwrap_or(0);
    (at(0), at(samples.len() / 2), samples.last().copied().unwrap_or(0))
}
