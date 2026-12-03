//! The caption strip's state, on the caption task and never on the voice path.
//! Pieces of the agent's speech wait until their audio is handed to the Echo,
//! then show as whole sentences, each with its language and, unless readings
//! are off, its ruby readings. Text leaves this module only as caption events;
//! the trace row holds counts and language tags.
use crate::bridge_mcp::bridge_presentation::Face;
use echo_ruby::Annotator;
use echo_screen_contract::caption::{
    CaptionBody, CaptionEvent, CaptionLang, CaptionSegment, MAX_LINE_BYTES, MAX_LINE_SEGMENTS,
};
use echo_sub_pacer::Position;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

const PENDING_MAX: usize = 256;
const LEADS_MAX: usize = 1024;
/// Every language a line can carry, in the order `caption.reply` lists them.
const LANGS: [CaptionLang; 5] = [
    CaptionLang::Und,
    CaptionLang::Ja,
    CaptionLang::ZhHans,
    CaptionLang::ZhHant,
    CaptionLang::Ko,
];

/// Adds each line's language and readings. Both annotators are pure and
/// never fail; a line's text never changes.
pub(crate) type Readings = &'static (dyn Annotator + Sync);

/// Where caption events go. Neither call may wait.
pub(crate) trait CaptionSink: Send {
    /// Some screen asked for captions; none when that is unknown this instant.
    fn wanted(&self) -> Option<bool>;
    /// How many screens took the event.
    fn send(&self, event: &CaptionEvent) -> usize;
}

/// What cleared the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    Linger,
    Cut,
    Mute,
    End,
    Hidden,
}

impl Reason {
    const ALL: [Self; 5] = [Self::Linger, Self::Cut, Self::Mute, Self::End, Self::Hidden];

    fn name(self) -> &'static str {
        match self {
            Self::Linger => "linger",
            Self::Cut => "cut",
            Self::Mute => "mute",
            Self::End => "end",
            Self::Hidden => "hidden",
        }
    }
}

/// The reply audio as the pacer last reported it: its position, what reset
/// it last, and when the last hand-off happened.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Audio {
    pub(crate) position: Position,
    pub(crate) reset: Reason,
    pub(crate) at: Option<Instant>,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            position: Position::default(),
            reset: Reason::End,
            at: None,
        }
    }
}

/// One assistant transcript piece and the reply audio received before it.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) generation: u64,
    pub(crate) anchor: u64,
    pub(crate) text: String,
    pub(crate) done: bool,
    pub(crate) at: Instant,
}

/// One reply's counts for `caption.reply`.
#[derive(Default)]
struct Reply {
    lines: u32,
    pieces: u32,
    dropped: u64,
    leads: Vec<u32>,
    taken: bool,
    /// The languages of the lines counted so far.
    langs: [bool; LANGS.len()],
    /// Lines counted so far that carried a reading.
    annotated: u32,
    /// The line still being said: its number, language and whether it has a
    /// reading. Only its last form counts, as a sentence's language can
    /// change while it grows (今日 alone reads as Chinese).
    open: Option<(u64, CaptionLang, bool)>,
    cleared: [bool; Reason::ALL.len()],
}

impl Reply {
    fn note(&mut self, line: u64, lang: CaptionLang, ruby: bool) {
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

    fn row(mut self) -> Value {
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

pub(crate) struct Strip {
    sink: Box<dyn CaptionSink>,
    linger: Duration,
    readings: Readings,
    /// The last text annotated and its result: a `done` repeats its line.
    annotated: Option<(String, CaptionLang, Vec<CaptionSegment>)>,
    pending: VecDeque<Piece>,
    audio: Audio,
    advanced: Option<Instant>,
    sentence: String,
    /// The utterance has had text since its last `done`.
    spoken: bool,
    line: u64,
    counted: Option<u64>,
    shown: bool,
    face: Face,
    reply: Option<Reply>,
    settled: bool,
    rows: Vec<Value>,
}

impl Strip {
    pub(crate) fn new(sink: Box<dyn CaptionSink>, linger: Duration, readings: Readings) -> Self {
        Self {
            sink,
            linger,
            readings,
            annotated: None,
            pending: VecDeque::new(),
            audio: Audio::default(),
            advanced: None,
            sentence: String::new(),
            spoken: false,
            line: 0,
            counted: None,
            shown: false,
            face: Face::Shown,
            reply: None,
            settled: false,
            rows: Vec::new(),
        }
    }

    /// A piece waits for its audio; one from before the latest cut never shows.
    pub(crate) fn piece(&mut self, piece: Piece) {
        if self.settled {
            self.close_reply();
        }
        let reply = self.reply.get_or_insert_default();
        reply.pieces += u32::from(!piece.text.is_empty());
        if piece.generation < self.audio.position.generation {
            return;
        }
        if self.pending.len() == PENDING_MAX {
            self.pending.pop_front();
            reply.dropped += 1;
        }
        self.pending.push_back(piece);
        // The audio may already have passed it while it was in flight.
        self.release(Instant::now(), false);
    }

    /// Pieces the voice loop could not hand over.
    pub(crate) fn dropped(&mut self, count: u64) {
        if count != 0 {
            self.reply.get_or_insert_default().dropped += count;
        }
    }

    /// The pacer handed a frame or threw its queue away.
    pub(crate) fn audio(&mut self, audio: Audio, now: Instant) {
        let previous = std::mem::replace(&mut self.audio, audio);
        if audio.position.generation != previous.position.generation {
            let generation = audio.position.generation;
            self.pending.retain(|piece| piece.generation >= generation);
            self.spoken = false;
            self.clear(audio.reset, now);
        }
        if audio.position.handed != previous.position.handed {
            self.advanced = Some(now);
        }
        self.release(now, false);
    }

    /// The reply ended: what is still waiting shows now, then lingers.
    pub(crate) fn settled(&mut self, now: Instant) {
        self.release(now, true);
        self.settled = true;
        if self.shown {
            self.advanced = Some(now);
        } else {
            self.close_reply();
        }
    }

    pub(crate) fn face(&mut self, face: Face, now: Instant) {
        self.face = face;
        match face {
            Face::Shown => {}
            Face::Muted => self.clear(Reason::Mute, now),
            Face::Hidden => self.clear(Reason::Hidden, now),
        }
    }

    pub(crate) fn linger_due(&self) -> Option<Instant> {
        self.advanced
            .filter(|_| self.shown)
            .map(|advanced| advanced + self.linger)
    }

    pub(crate) fn linger(&mut self, now: Instant) {
        if self.linger_due().is_some_and(|due| due <= now) {
            self.clear(Reason::Linger, now);
        }
    }

    /// The run's captions are over.
    pub(crate) fn end(&mut self, now: Instant) {
        self.clear(Reason::End, now);
        self.close_reply();
    }

    pub(crate) fn take_rows(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.rows)
    }

    fn release(&mut self, now: Instant, all: bool) {
        let Position { generation, handed, .. } = self.audio.position;
        while let Some(front) = self.pending.front() {
            if front.generation > generation || (!all && front.anchor >= handed) {
                break;
            }
            let Some(piece) = self.pending.pop_front() else { break };
            if piece.generation < generation {
                continue;
            }
            let reply = self.reply.get_or_insert_default();
            if reply.leads.len() < LEADS_MAX {
                let lead = now.saturating_duration_since(piece.at).as_millis();
                reply.leads.push(u32::try_from(lead).unwrap_or(u32::MAX));
            }
            self.take(&piece.text, piece.done, now);
        }
    }

    fn take(&mut self, text: &str, done: bool, now: Instant) {
        // A `done` repeats the utterance's text: it counts only when no delta came.
        if !done || !self.spoken {
            self.sentence.push_str(text);
        }
        self.spoken = !done && (self.spoken || !text.is_empty());
        while let Some(end) = sentence_end(&self.sentence) {
            let rest = self.sentence.split_off(end).trim_start().to_owned();
            let line = std::mem::replace(&mut self.sentence, rest);
            self.emit(line.trim(), true, now);
        }
        if done {
            let line = std::mem::take(&mut self.sentence);
            self.emit(line.trim(), true, now);
        } else {
            let line = self.sentence.trim().to_owned();
            self.emit(&line, false, now);
        }
    }

    fn emit(&mut self, text: &str, done: bool, now: Instant) {
        if text.is_empty() {
            return;
        }
        let line = self.line;
        self.line += u64::from(done);
        let (lang, segments) = self.annotate(text);
        let ruby = segments
            .iter()
            .any(|segment| matches!(segment, CaptionSegment::Ruby { .. }));
        let reply = self.reply.get_or_insert_default();
        if self.counted != Some(line) {
            self.counted = Some(line);
            reply.lines += 1;
        }
        reply.note(line, lang, ruby);
        if self.face != Face::Shown {
            return;
        }
        let body = CaptionBody::Line {
            line,
            lang,
            segments,
            done,
        };
        let at_ms = self.audio.position.heard_ms;
        self.send(body, at_ms, now);
    }

    /// The line's language and segments. Segments that do not spell the text
    /// exactly, or exceed the cap, give the text as one bare segment.
    fn annotate(&mut self, text: &str) -> (CaptionLang, Vec<CaptionSegment>) {
        if let Some((last, lang, segments)) = &self.annotated
            && last == text
        {
            return (*lang, segments.clone());
        }
        let (lang, mut segments) = self.readings.annotate(text);
        if segments.len() > MAX_LINE_SEGMENTS || !spells(&segments, text) {
            segments = vec![CaptionSegment::Text { text: text.into() }];
        }
        self.annotated = Some((text.to_owned(), lang, segments.clone()));
        (lang, segments)
    }

    fn clear(&mut self, reason: Reason, now: Instant) {
        if !self.sentence.trim().is_empty() {
            self.line += 1;
        }
        self.sentence.clear();
        self.advanced = None;
        if self.shown {
            self.shown = false;
            let at_ms = match reason {
                Reason::Linger => self.audio.position.heard_ms + duration_ms(self.linger),
                _ => self.clock(now),
            };
            self.send(CaptionBody::Clear, at_ms, now);
            if let Some(reply) = &mut self.reply {
                reply.cleared[Reason::ALL.iter().position(|each| *each == reason).unwrap_or(0)] = true;
            }
        }
        if self.settled {
            self.close_reply();
        }
    }

    fn send(&mut self, body: CaptionBody, at_ms: u64, now: Instant) {
        let event = CaptionEvent {
            sent_ms: self.clock(now),
            at_ms,
            body,
        };
        let taken = self.sink.send(&event);
        let reply = self.reply.get_or_insert_default();
        if taken != 0 {
            reply.taken = true;
            self.shown |= matches!(event.body, CaptionBody::Line { .. });
        } else if self.sink.wanted() == Some(true) {
            reply.dropped += 1;
        }
    }

    /// Now on the lip-sync clock, from the last hand-off.
    fn clock(&self, now: Instant) -> u64 {
        let since = self
            .audio
            .at
            .map_or(0, |at| duration_ms(now.saturating_duration_since(at)));
        self.audio.position.sent_ms.saturating_add(since)
    }

    fn close_reply(&mut self) {
        self.settled = false;
        if let Some(reply) = self.reply.take() {
            self.rows.push(reply.row());
        }
    }
}

/// The segments' text, in order, is exactly `text`.
fn spells(segments: &[CaptionSegment], text: &str) -> bool {
    let mut rest = text;
    for segment in segments {
        match rest.strip_prefix(segment.text()) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    rest.is_empty()
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Where the first whole sentence ends: after `。！？` or a newline, after
/// `.!?` once a space follows, or at a space before the line cap.
fn sentence_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    while let Some((index, char)) = chars.next() {
        let end = index + char.len_utf8();
        if end > MAX_LINE_BYTES {
            let head = &text[..index];
            return Some(head.rfind(char::is_whitespace).filter(|at| *at > 0).unwrap_or(index));
        }
        let ends = match char {
            '。' | '！' | '？' | '\n' => true,
            '.' | '!' | '?' => chars.peek().is_some_and(|(_, next)| next.is_whitespace()),
            _ => false,
        };
        if ends {
            return Some(end);
        }
    }
    None
}

#[cfg(test)]
#[path = "caption_strip_tests.rs"]
mod tests;
