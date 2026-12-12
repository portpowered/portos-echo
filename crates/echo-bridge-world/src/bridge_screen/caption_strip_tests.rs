use super::*;
use echo_screen_server::CaptionSent;
use pace::{EARLY_MS, FRAME_MS};
use serde_json::json;
use std::io::Write as _;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Sink {
    events: Arc<Mutex<Vec<CaptionEvent>>>,
    full: Arc<Mutex<bool>>,
}

impl CaptionSink for Sink {
    fn send(&self, event: &CaptionEvent) -> impl Future<Output = CaptionSent> + Send {
        let full = *self.full.lock().unwrap();
        if !full {
            self.events.lock().unwrap().push(event.clone());
        }
        std::future::ready(CaptionSent {
            taken: usize::from(!full),
            listening: true,
        })
    }
}

/// An event as `(line, text, at_ms)`; a clear is `(None, "", at_ms)`.
type Shown = (Option<u64>, String, u64);

impl Sink {
    fn take(&self) -> Vec<Shown> {
        let events = std::mem::take(&mut *self.events.lock().unwrap());
        events
            .into_iter()
            .map(|event| match event.body {
                CaptionBody::Line {
                    line, segments, done, ..
                } => {
                    assert!(done, "an event shows whole");
                    (
                        Some(line),
                        segments.iter().map(CaptionSegment::text).collect(),
                        event.at_ms,
                    )
                }
                CaptionBody::Clear => (None, String::new(), event.at_ms),
            })
            .collect()
    }
}

fn line(line: u64, text: &str, at_ms: u64) -> Shown {
    (Some(line), text.into(), at_ms)
}

fn clear(at_ms: u64) -> Shown {
    (None, String::new(), at_ms)
}

/// Each line's text, in order.
fn texts(shown: &[Shown]) -> Vec<&str> {
    shown
        .iter()
        .filter(|each| each.0.is_some())
        .map(|each| each.1.as_str())
        .collect()
}

const LINGER: Duration = Duration::from_millis(2500);
/// Frames received ahead of their hand-off: the jitter cushion.
const CUSHION: u64 = 5;

/// A reply's audio on the paused clock, one 20 ms frame a step: frame `n`
/// is received `CUSHION` frames before it is handed at `1000 + 20 n` ms on
/// the lip-sync clock, and heard 200 ms after that.
struct Voice {
    strip: Strip<Sink>,
    sink: Sink,
    generation: u64,
    frame: u64,
    quiet: u64,
}

fn heard_ms(frame: u64) -> u64 {
    1200 + FRAME_MS * frame
}

impl Voice {
    fn new(readings: Readings) -> Self {
        let sink = Sink::default();
        let strip = Strip::new(sink.clone(), LINGER, readings);
        Self {
            strip,
            sink,
            generation: 1,
            frame: 0,
            quiet: 0,
        }
    }

    fn audio(&self) -> Audio {
        Audio {
            position: Position {
                generation: self.generation,
                received: self.frame + CUSHION,
                handed: self.frame,
                heard_ms: heard_ms(self.frame),
                sent_ms: heard_ms(self.frame) - 200,
            },
            reset: Reset::Cut,
            at: Some(Instant::now()),
            quiet: self.quiet,
        }
    }

    /// A transcript piece, anchored to the audio received so far.
    async fn say(&mut self, text: &str, done: bool) {
        let piece = Piece {
            generation: self.generation,
            anchor: self.frame + CUSHION,
            text: text.into(),
            done,
            at: Instant::now(),
            face: Face::Shown,
        };
        self.strip.piece(piece).await;
    }

    /// `count` frames handed, waking the strip whenever it is due.
    async fn frames(&mut self, count: u64) {
        for _ in 0..count {
            tokio::time::advance(Duration::from_millis(FRAME_MS)).await;
            self.frame += 1;
            self.strip.audio(self.audio(), Instant::now()).await;
            self.wake().await;
        }
    }

    /// `ms` of time with no audio.
    async fn idle(&mut self, ms: u64) {
        for _ in 0..ms / FRAME_MS {
            tokio::time::advance(Duration::from_millis(FRAME_MS)).await;
            self.wake().await;
        }
    }

    async fn wake(&mut self) {
        let now = Instant::now();
        if self.strip.due().is_some_and(|due| due <= now) {
            self.strip.tick(now).await;
        }
    }
}

/// A three-sentence reply of 125 characters, its text all sent within its
/// first second, its audio said over 8.4 s at 15 characters a second.
const REPLY: [&str; 3] = [
    "The Moon is about 384,000 km from Earth. ",
    "Its light reaches us in about 1.3 seconds. ",
    "So a radio call to it has a short delay.",
];
/// Frames of quiet before the first word.
const LEAD_IN: u64 = 10;
const SPEECH_FRAMES: u64 = 420;

/// The frame each sentence starts being said at.
fn said_at() -> Vec<u64> {
    let total: usize = REPLY.iter().map(|sentence| sentence.len()).sum();
    let mut before = 0;
    REPLY
        .iter()
        .map(|sentence| {
            let at = LEAD_IN + SPEECH_FRAMES * u64::try_from(before).unwrap() / u64::try_from(total).unwrap();
            before += sentence.len();
            at
        })
        .collect()
}

/// The reply, one word a piece over its first second, then its audio, its
/// `done` once the audio is all received, and its end.
async fn realtime_reply(voice: &mut Voice) {
    let words: Vec<String> = REPLY.concat().split_inclusive(' ').map(str::to_owned).collect();
    let per_word = 50 / u64::try_from(words.len()).unwrap();
    for word in &words {
        voice.say(word, false).await;
        voice.frames(per_word).await;
    }
    voice.frames(LEAD_IN + SPEECH_FRAMES + CUSHION - voice.frame).await;
    voice.say(&REPLY.concat(), true).await;
    voice.frames(20).await;
    voice.strip.settled(Instant::now()).await;
}

/// Over Realtime the whole text arrives in the first second, before most of
/// its sound. Each sentence shows whole, in place of the one before, at most
/// half a second before its first word is heard and never after the next sentence
/// starts, and stays at least its reading time.
#[tokio::test(start_paused = true)]
async fn sentences_sent_ahead_of_their_audio_show_whole_as_they_are_said() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    realtime_reply(&mut voice).await;
    voice.idle(3000).await;
    let shown = voice.sink.take();
    assert_eq!(texts(&shown), REPLY.map(str::trim));
    let lines: Vec<&Shown> = shown.iter().filter(|each| each.0.is_some()).collect();
    let said = said_at();
    let mut ahead = Vec::new();
    for (index, shown_line) in lines.iter().enumerate() {
        let heard = heard_ms(said[index]);
        ahead.push(i64::try_from(heard).unwrap() - i64::try_from(shown_line.2).unwrap());
        // Never more than one sentence behind what is heard.
        if let Some(next) = said.get(index + 1) {
            assert!(
                shown_line.2 < heard_ms(*next),
                "line {index} showed after the next was said"
            );
        }
        let script = chunk::Script::of(&shown_line.1);
        let chars = u64::try_from(shown_line.1.chars().count()).unwrap();
        // The last stays until the next reply: only the others have left.
        let Some(after) = shown.iter().skip_while(|each| *each != *shown_line).nth(1) else {
            continue;
        };
        let up = Duration::from_millis(after.2 - shown_line.2);
        assert!(up >= pace::reading(script, chars), "line {index} was up {up:?}");
    }
    writeln!(
        std::io::stdout(),
        "CAPTIONS shown ahead of the first word heard, ms: {ahead:?}"
    )
    .unwrap();
    // The estimate starts at the first piece's audio, a little before the first word.
    assert!(
        ahead.iter().all(|ms| (0..=EARLY_MS.cast_signed() + 200).contains(ms)),
        "{ahead:?}"
    );
    // Each line replaces the one before at the same moment; the last stays.
    assert_eq!(shown[1], clear(shown[2].2));
    assert_eq!(shown[3], clear(shown[4].2));
    assert_eq!(shown.len(), 5);
    // Its row closed once the last event was read, before the call's end.
    let row = &voice.strip.take_rows()[0];
    assert_eq!(
        (row["lines"].clone(), row["skipped"].clone(), row["cleared"].clone()),
        (json!(3), json!(0), json!([]))
    );
    assert!(row["cps"]["max"].as_u64().unwrap() <= 17, "{row}");
    // The shortest event, 40 characters, is up its reading time at least.
    assert!(row["shown_ms"]["min"].as_u64().unwrap() >= 2352, "{row}");
}

/// The reply taught the speaking rate: the next one, said a fifth slower,
/// is placed by what the first measured.
#[tokio::test(start_paused = true)]
async fn a_finished_reply_teaches_the_speaking_rate() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    realtime_reply(&mut voice).await;
    // 125 characters with their pauses, over the audio from the first
    // piece's anchor to the hand-off that took the `done`.
    let measured = (LEAD_IN + SPEECH_FRAMES + CUSHION + 1 - CUSHION) * FRAME_MS / 125;
    assert_eq!(voice.strip.rates.ms(chunk::Script::Latin), (67 * 7 + measured * 3) / 10);
}

/// A voice faster than anyone reads: each event stays its reading time,
/// and events whose audio has started join the one that shows, while they
/// fit two lines. No word is left out.
#[tokio::test(start_paused = true)]
async fn when_the_voice_outpaces_reading_events_join_and_no_word_is_left_out() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    let quick = ["One. ", "Two. ", "Three. ", "Four. ", "Five. ", "Six. ", "Seven."];
    for word in quick {
        voice.say(word, false).await;
    }
    // Each word is said in 400 ms; each event stays at least 833 ms.
    voice.frames(7 * 20 + CUSHION).await;
    voice.say(&quick.concat(), true).await;
    voice.frames(5).await;
    voice.strip.settled(Instant::now()).await;
    voice.idle(4000).await;
    let shown = voice.sink.take();
    let lines = texts(&shown);
    assert_eq!(lines.join(" "), quick.concat(), "{lines:?}");
    assert!(lines.len() < quick.len(), "{lines:?}");
    for pair in shown.windows(2).filter(|pair| pair[0].0.is_some()) {
        let least = pace::reading(chunk::Script::Latin, u64::try_from(pair[0].1.len()).unwrap());
        assert!(Duration::from_millis(pair[1].2 - pair[0].2) >= least, "{shown:?}");
    }
    let row = &voice.strip.take_rows()[0];
    let joined = row["joined"].as_u64().unwrap();
    assert_eq!(
        (row["skipped"].clone(), joined + u64::try_from(lines.len()).unwrap()),
        (json!(0), 7)
    );
}

/// A barge-in cut: what shows stays, no word of the cut reply shows after
/// it, and the answer's first event replaces it.
#[tokio::test(start_paused = true)]
async fn a_cut_keeps_what_shows_and_words_from_before_it_never_show() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    voice.say("A long story about a keeper. ", false).await;
    voice.say("Never-shown words about the sea. ", false).await;
    voice.frames(CUSHION + 1).await;
    assert_eq!(texts(&voice.sink.take()), ["A long story about a keeper."]);
    voice.generation = 2;
    voice.frames(100).await;
    assert_eq!(voice.sink.take(), []);
    // A piece sent before the cut arrives after it.
    voice.generation = 1;
    voice.say(" and the lamp.", false).await;
    voice.generation = 2;
    voice.say("Sure. ", false).await;
    voice.frames(CUSHION + 1).await;
    let shown = voice.sink.take();
    assert_eq!(shown, [clear(shown[1].2), line(1, "Sure.", shown[1].2)]);
    voice.strip.settled(Instant::now()).await;
    voice.strip.end(Instant::now()).await;
    let rows = voice.strip.take_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["cleared"], json!(["end"]));
    assert_eq!(
        (rows[0]["lines"].clone(), rows[0]["pieces"].clone()),
        (json!(2), json!(4))
    );
}

/// The user's turn clears nothing: the last event stays until the next
/// reply's first event replaces it. Its row closes once it is read; the
/// call's end clears it a linger later.
#[tokio::test(start_paused = true)]
async fn the_last_event_stays_through_the_users_turn_until_the_next_reply_replaces_it() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    voice.say("Bye.", true).await;
    voice.frames(CUSHION + 1).await;
    let shown = voice.sink.take();
    let heard = heard_ms(voice.frame);
    assert_eq!(shown, [line(0, "Bye.", heard - 200)]);
    voice.strip.settled(Instant::now()).await;
    assert_eq!(voice.strip.take_rows().len(), 0);
    assert_eq!(voice.strip.due(), Some(Instant::now() + pace::MIN_SHOW));
    // The user talks for ten seconds.
    voice.idle(10_000).await;
    assert_eq!(voice.sink.take(), []);
    assert_eq!(voice.strip.due(), None);
    let rows = voice.strip.take_rows();
    assert_eq!(
        (
            rows[0]["lines"].clone(),
            rows[0]["cleared"].clone(),
            rows[0]["lead_ms"].clone(),
            rows[0]["shown_ms"]["max"].clone()
        ),
        (json!(1), json!([]), json!({"p50": 120, "max": 120}), json!(833))
    );
    voice.say("Hello again.", true).await;
    voice.frames(CUSHION + 1).await;
    let at = heard_ms(voice.frame) - 200;
    assert_eq!(voice.sink.take(), [clear(at), line(1, "Hello again.", at)]);
    voice.strip.end(Instant::now()).await;
    assert_eq!(voice.sink.take(), [clear(at + 2500)]);
}

/// No event stays up past 7 s while another waits, even when the audio
/// stalls short of the next one's start.
#[tokio::test(start_paused = true)]
async fn an_event_gives_way_after_seven_seconds_even_while_the_audio_stalls() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    voice.say("Still talking. Next words. ", false).await;
    voice.frames(CUSHION + 1).await;
    let shown_ms = voice.sink.take()[0].2;
    voice.idle(8000).await;
    let at = shown_ms + 7000;
    assert_eq!(voice.sink.take(), [clear(at), line(1, "Next words.", at)]);
}

#[tokio::test(start_paused = true)]
async fn mute_and_covering_screens_clear_and_words_said_meanwhile_never_show() {
    let mut voice = Voice::new(&echo_ruby::Bare);
    voice.say("One. ", false).await;
    voice.frames(CUSHION + 1).await;
    voice.strip.face(Face::Muted, Instant::now()).await;
    let shown = voice.sink.take();
    assert_eq!(texts(&shown), ["One."]);
    assert_eq!(shown.last().unwrap().0, None);
    // Said while muted: the event is due during the mute and never shows.
    voice.say("Two-hidden words here. ", false).await;
    voice.frames(60).await;
    voice.strip.face(Face::Hidden, Instant::now()).await;
    voice.strip.face(Face::Shown, Instant::now()).await;
    voice.say("Three. ", false).await;
    voice.frames(60).await;
    assert_eq!(texts(&voice.sink.take()), ["Three."]);
    voice.strip.face(Face::Hidden, Instant::now()).await;
    voice.strip.end(Instant::now()).await;
    assert_eq!(voice.strip.take_rows()[0]["cleared"], json!(["mute", "hidden"]));
}

/// The strip learns of a mute only from the hand-offs, after the face is
/// back: what was said over the muted frames never shows.
#[tokio::test(start_paused = true)]
async fn words_handed_while_muted_never_show_nor_join_the_words_after_them() {
    let mut voice = Voice::new(&echo_ruby::Bare);
    voice.say("Before. ", false).await;
    voice.frames(CUSHION + 1).await;
    voice.say("Muted words", false).await;
    voice.quiet = 40;
    voice.frames(1).await;
    voice.say(" and their end. ", false).await;
    voice.frames(40).await;
    voice.say("Later words. ", false).await;
    voice.frames(150).await;
    assert_eq!(texts(&voice.sink.take()), ["Before.", "Later words."]);
}

#[tokio::test(start_paused = true)]
async fn an_untaken_event_is_counted_as_dropped_and_a_late_transcript_shows_at_settle() {
    let mut voice = Voice::new(&echo_ruby::Bare);
    voice.strip.dropped(2);
    *voice.sink.full.lock().unwrap() = true;
    voice.say("Lost. ", false).await;
    voice.frames(CUSHION + 1).await;
    *voice.sink.full.lock().unwrap() = false;
    // Text that arrives after all its audio waits for the reply's end.
    voice.say("Found", false).await;
    voice.idle(1000).await;
    assert_eq!(voice.sink.take(), []);
    voice.strip.settled(Instant::now()).await;
    assert_eq!(texts(&voice.sink.take()), ["Found"]);
    voice.strip.end(Instant::now()).await;
    let row = &voice.strip.take_rows()[0];
    assert_eq!((row["dropped"].clone(), row["taken"].clone()), (json!(3), json!(true)));
}

#[path = "caption_strip/caption_readings_tests.rs"]
mod readings;
