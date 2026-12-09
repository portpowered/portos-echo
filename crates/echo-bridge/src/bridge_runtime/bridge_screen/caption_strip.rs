//! The caption strip's state, on the caption task and never on the voice path.
//! Pieces of the agent's speech, often seconds ahead of their sound, wait
//! until the audio received before them is handed to the Echo. Their words
//! are then cut into events (`chunk`): whole sentences, or clauses of long
//! ones, that fit two lines. Each event shows whole, one at a time, as its
//! audio is estimated to start, and stays up at least its reading time
//! (`pace`). No word is left out: an event that falls behind the voice takes
//! the next ones in while they fit. The last event stays until the next
//! reply's first replaces it; only mute, a covering screen and the call's end
//! clear the strip. Text leaves this module only as caption events; the
//! trace row holds counts, timings and language tags.
use crate::bridge_mcp::bridge_presentation::Face;
use echo_screen_contract::caption::{CaptionBody, CaptionEvent, CaptionLang, CaptionSegment, MAX_LINE_SEGMENTS};
use echo_sub_pacer::Position;
use serde_json::Value;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

#[path = "caption_strip/caption_chunk.rs"]
mod chunk;
#[path = "caption_strip/caption_input.rs"]
mod input;
#[path = "caption_strip/caption_pace.rs"]
mod pace;
#[path = "caption_strip/caption_reply.rs"]
mod reply;
use chunk::Chunker;
use input::spells;
pub(crate) use input::{Audio, CaptionSink, Piece, Readings, Reason, Reset};
use pace::{Block, MAX_SHOW, Rates, Utterance};
use reply::Reply;

const PENDING_MAX: usize = 256;
/// Events cut and not yet shown, minutes of speech: only a transcript with
/// no audio to speak it reaches this. Past it the newest are skipped.
const QUEUE_MAX: usize = 64;
/// Every language a line can carry, in the order `caption.reply` lists them.
const LANGS: [CaptionLang; 5] = [
    CaptionLang::Und,
    CaptionLang::Ja,
    CaptionLang::ZhHans,
    CaptionLang::ZhHant,
    CaptionLang::Ko,
];

/// The event on screen: when it showed, how long it must stay, its size,
/// and whether its reply's row has counted it.
struct OnScreen {
    at: Instant,
    least: Duration,
    chars: u64,
    counted: bool,
}

pub(crate) struct Strip<S> {
    sink: S,
    /// How long the last event stays after the call ends.
    linger: Duration,
    readings: Readings,
    /// The last text annotated and its result.
    annotated: Option<(String, CaptionLang, Vec<CaptionSegment>)>,
    pending: VecDeque<Piece>,
    audio: Audio,
    /// The utterance's words not yet cut, and the face they were said under.
    chunker: Chunker,
    said: Face,
    utterance: Utterance,
    rates: Rates,
    queue: VecDeque<Block>,
    current: Option<OnScreen>,
    /// The utterance has had text since its last `done`.
    spoken: bool,
    line: u64,
    shown: bool,
    face: Face,
    reply: Option<Reply>,
    settled: bool,
    rows: Vec<Value>,
}

impl<S: CaptionSink> Strip<S> {
    pub(crate) fn new(sink: S, linger: Duration, readings: Readings) -> Self {
        Self {
            sink,
            linger,
            readings,
            annotated: None,
            pending: VecDeque::new(),
            audio: Audio::default(),
            chunker: Chunker::default(),
            said: Face::Shown,
            utterance: Utterance::default(),
            rates: Rates::default(),
            queue: VecDeque::new(),
            current: None,
            spoken: false,
            line: 0,
            shown: false,
            face: Face::Shown,
            reply: None,
            settled: false,
            rows: Vec::new(),
        }
    }

    /// A piece waits for its audio; one from before the latest cut never shows.
    pub(crate) async fn piece(&mut self, piece: Piece) {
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
        self.advance(Instant::now(), false).await;
    }

    /// Pieces the voice loop could not hand over.
    pub(crate) fn dropped(&mut self, count: u64) {
        if count != 0 {
            self.reply.get_or_insert_default().dropped += count;
        }
    }

    /// The pacer handed a frame or threw its queue away. Words from before a
    /// cut never show; what already shows stays.
    pub(crate) async fn audio(&mut self, audio: Audio, now: Instant) {
        let previous = std::mem::replace(&mut self.audio, audio);
        if audio.position.generation != previous.position.generation {
            let generation = audio.position.generation;
            self.pending.retain(|piece| piece.generation >= generation);
            self.forget();
            if audio.reset == Reset::End {
                self.clear(Reason::End, now).await;
            }
        }
        self.advance(now, false).await;
    }

    /// The reply ended: what is still waiting is due now, each event for its
    /// reading time; the last stays.
    pub(crate) async fn settled(&mut self, now: Instant) {
        self.advance(now, true).await;
        self.settled = true;
        self.close_if_over(now);
    }

    pub(crate) async fn face(&mut self, face: Face, now: Instant) {
        self.face = face;
        match face {
            Face::Shown => {}
            Face::Muted => self.clear(Reason::Mute, now).await,
            Face::Hidden => self.clear(Reason::Hidden, now).await,
        }
    }

    /// When the strip next changes without new input: the event on screen
    /// has stayed its reading time and another is due, or a settled reply's
    /// last event has been read and its row can close.
    pub(crate) fn due(&self) -> Option<Instant> {
        let Some(current) = &self.current else {
            return self.queue.front().and_then(|block| self.due_at(block));
        };
        if self.queue.is_empty() {
            let open = self.settled && self.reply.is_some();
            return open.then_some(current.at + current.least);
        }
        let next = self.queue.front().and_then(|block| self.due_at(block));
        let next = next.map_or(current.at + MAX_SHOW, |next| next.min(current.at + MAX_SHOW));
        Some(next.max(current.at + current.least))
    }

    pub(crate) async fn tick(&mut self, now: Instant) {
        self.advance(now, false).await;
    }

    /// The call is over: the last event stays its linger, then goes.
    pub(crate) async fn end(&mut self, now: Instant) {
        self.clear(Reason::End, now).await;
        self.close_reply();
    }

    pub(crate) fn take_rows(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.rows)
    }

    /// Take what the audio reached, then show the next event when it is due:
    /// once the one on screen has stayed its reading time, a little before
    /// the next one's audio, or when the one on screen has been up
    /// `MAX_SHOW`.
    async fn advance(&mut self, now: Instant, all: bool) {
        self.gate(now, all);
        // Words said while the face was not shown were never to show.
        let quiet = self.audio.quiet;
        self.queue
            .retain(|block| block.face == Face::Shown && block.start >= quiet);
        loop {
            if self
                .current
                .as_ref()
                .is_some_and(|current| now < current.at + current.least)
            {
                break;
            }
            let hearing = self.hearing(now);
            let overstayed = self
                .current
                .as_ref()
                .is_some_and(|current| now >= current.at + MAX_SHOW);
            if !self.queue.front().is_some_and(|block| overstayed || block.due(hearing)) {
                break;
            }
            let Some(mut block) = self.queue.pop_front() else { break };
            // Behind the voice, the events whose audio has started too join
            // this one while they fit: the strip catches up and leaves no
            // word out.
            while let Some(next) = self.queue.front()
                && next.started(hearing)
                && block.fits(next)
            {
                let Some(next) = self.queue.pop_front() else { break };
                block.join(&next);
                self.reply.get_or_insert_default().joined += 1;
            }
            self.show(block, now).await;
        }
        self.close_if_over(now);
    }

    /// Pieces whose audio was handed, or all of them once the reply settled.
    /// One said or handed while the face was not shown stays off the screen:
    /// the pacer may hold words said while muted until after the unmute.
    fn gate(&mut self, now: Instant, all: bool) {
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
            reply.lead(now.saturating_duration_since(piece.at));
            let said = if piece.face != Face::Shown {
                piece.face
            } else if piece.anchor < self.audio.quiet {
                Face::Muted
            } else {
                Face::Shown
            };
            // A reply's end forced through has not had all its audio handed.
            let heard = piece.anchor < handed;
            self.take(&piece, said, heard);
        }
        if all {
            self.finish(false);
        }
    }

    fn take(&mut self, piece: &Piece, said: Face, heard: bool) {
        // Words said while the face was not shown never join words that show.
        if said != self.said {
            self.chunker.clear();
            self.said = said;
        }
        self.utterance.begin(piece.anchor);
        // A `done` repeats the utterance's text: it counts only when no delta came.
        if !piece.done || !self.spoken {
            self.chunker.push(&piece.text);
        }
        self.spoken = !piece.done && (self.spoken || !piece.text.is_empty());
        self.cut(false);
        if piece.done {
            self.finish(heard);
        }
    }

    /// Cut the events the words hold, each placed in the audio.
    fn cut(&mut self, done: bool) {
        while let Some((text, script)) = self.chunker.next(done) {
            let start = self.utterance.place(&self.rates, &text, script);
            if self.queue.len() == QUEUE_MAX {
                self.reply.get_or_insert_default().skipped += 1;
                continue;
            }
            let (face, ended) = (self.said, false);
            self.queue.push_back(Block {
                text,
                script,
                start,
                face,
                ended,
            });
        }
    }

    /// The utterance is over: its last words are cut and every event is due.
    /// One whose audio was all handed teaches the speaking rate.
    fn finish(&mut self, heard: bool) {
        self.cut(true);
        for block in &mut self.queue {
            block.ended = true;
        }
        if heard {
            self.utterance.learn(&mut self.rates, self.audio.position.handed);
        }
        self.utterance = Utterance::default();
    }

    /// Show `block` now in place of the event on screen. Nothing waits on
    /// the page, so a cut has nothing there to take back. While the screen
    /// does not show the face, the event is dropped.
    async fn show(&mut self, block: Block, now: Instant) {
        if self.face != Face::Shown {
            return;
        }
        let at_ms = self.clock(now);
        let start_ms = self.heard_ms(block.start);
        let chars = u64::try_from(block.text.chars().count()).unwrap_or(u64::MAX);
        self.leave(now);
        self.reply.get_or_insert_default();
        if self.shown {
            // The next event replaces the last whole, at the same moment.
            self.send(CaptionBody::Clear, at_ms, now).await;
        }
        let (lang, segments) = self.annotate(&block.text);
        let ruby = segments
            .iter()
            .any(|segment| matches!(segment, CaptionSegment::Ruby { .. }));
        let reply = self.reply.get_or_insert_default();
        reply.note(lang, ruby);
        reply.behind(at_ms.saturating_sub(start_ms));
        reply.ahead(start_ms.saturating_sub(at_ms));
        let line = self.line;
        self.line += 1;
        let body = CaptionBody::Line {
            line,
            lang,
            segments,
            done: true,
        };
        self.send(body, at_ms, now).await;
        let least = pace::reading(block.script, chars);
        self.current = Some(OnScreen {
            at: now,
            least,
            chars,
            counted: false,
        });
    }

    /// The event on screen leaves at `at`; a row it was not counted in yet
    /// counts how long it stayed.
    fn leave(&mut self, at: Instant) {
        if let Some(current) = self.current.take()
            && !current.counted
        {
            let shown = at.saturating_duration_since(current.at);
            self.reply.get_or_insert_default().shown(current.chars, shown);
        }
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

    /// Words from before a cut, and the events cut from them, never show.
    fn forget(&mut self) {
        self.chunker.clear();
        self.queue.clear();
        self.utterance = Utterance::default();
        self.spoken = false;
    }

    /// Clear the strip: at once, or a linger later at the call's end. The
    /// page holds the clear until then; the next call's stream drops it.
    async fn clear(&mut self, reason: Reason, now: Instant) {
        let linger = if reason == Reason::End {
            self.linger
        } else {
            Duration::ZERO
        };
        let at_ms = self.clock(now) + duration_ms(linger);
        self.leave(now + linger);
        if self.shown {
            self.shown = false;
            self.send(CaptionBody::Clear, at_ms, now).await;
            if let Some(reply) = &mut self.reply {
                reply.cleared[Reason::ALL.iter().position(|each| *each == reason).unwrap_or(0)] = true;
            }
        }
        self.close_if_over(now);
    }

    /// Waits for the screen; a screen that asked and did not take it, being
    /// behind, counts as a drop.
    async fn send(&mut self, body: CaptionBody, at_ms: u64, now: Instant) {
        let event = CaptionEvent {
            sent_ms: self.clock(now),
            at_ms,
            body,
        };
        let sent = self.sink.send(&event).await;
        if sent.taken != 0 {
            self.shown |= matches!(event.body, CaptionBody::Line { .. });
        }
        // The call's end may clear after the last reply's row closed.
        let Some(reply) = &mut self.reply else { return };
        if sent.taken != 0 {
            reply.taken = true;
        } else if sent.listening {
            reply.dropped += 1;
        }
    }

    /// A settled reply with nothing left to show writes its row once its
    /// last event has stayed its reading time. That event stays on screen,
    /// counted at its reading time.
    fn close_if_over(&mut self, now: Instant) {
        if !self.settled || !self.queue.is_empty() {
            return;
        }
        if let Some(current) = &mut self.current {
            if now < current.at + current.least {
                return;
            }
            if !current.counted {
                current.counted = true;
                let (chars, least) = (current.chars, current.least);
                self.reply.get_or_insert_default().shown(chars, least);
            }
        }
        self.close_reply();
    }

    fn close_reply(&mut self) {
        self.settled = false;
        if let Some(reply) = self.reply.take() {
            self.rows.push(reply.row());
        }
    }
}

fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "caption_strip_tests.rs"]
mod tests;
