//! One reply's counts for its `caption.reply` trace row: structure only,
//! never text.
use super::{LANGS, Reason};
use echo_screen_contract::caption::CaptionLang;
use serde_json::{Value, json};

/// One reply's counts for `caption.reply`.
#[derive(Default)]
pub(super) struct Reply {
    pub(super) lines: u32,
    pub(super) pieces: u32,
    pub(super) dropped: u64,
    pub(super) leads: Vec<u32>,
    pub(super) taken: bool,
    /// The languages of the lines counted so far.
    langs: [bool; LANGS.len()],
    /// Lines counted so far that carried a reading.
    annotated: u32,
    /// The line still being said: its number, language and whether it has a
    /// reading. Only its last form counts, as a sentence's language can
    /// change while it grows (今日 alone reads as Chinese).
    open: Option<(u64, CaptionLang, bool)>,
    pub(super) cleared: [bool; Reason::ALL.len()],
}

impl Reply {
    pub(super) fn note(&mut self, line: u64, lang: CaptionLang, ruby: bool) {
        if self.open.is_some_and(|(open, ..)| open != line) {
            self.fold();
        }
        self.open = Some((line, lang, ruby));
    }

    fn fold(&mut self) {
        if let Some((_, lang, ruby)) = self.open.take() {
            if let Some(index) = LANGS.iter().position(|each| *each == lang) {
                self.langs[index] = true;
            }
            self.annotated += u32::from(ruby);
        }
    }

    pub(super) fn row(mut self) -> Value {
        self.fold();
        self.leads.sort_unstable();
        let p50 = self.leads.get(self.leads.len() / 2).copied().unwrap_or(0);
        let max = self.leads.last().copied().unwrap_or(0);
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
        json!({
            "lines": self.lines,
            "pieces": self.pieces,
            "dropped": self.dropped,
            "annotated": self.annotated,
            "lang": lang,
            "lead_ms": {"p50": p50, "max": max},
            "taken": self.taken,
            "cleared": cleared,
        })
    }
}
