use super::*;
use serde_json::json;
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

impl Sink {
    /// Each event as `(line, text, done, at_ms)`; a clear is `(u64::MAX, "", true, at_ms)`.
    fn take(&self) -> Vec<(u64, String, bool, u64)> {
        let events = std::mem::take(&mut *self.events.lock().unwrap());
        events
            .into_iter()
            .map(|event| match event.body {
                CaptionBody::Line {
                    line, segments, done, ..
                } => (
                    line,
                    segments.iter().map(CaptionSegment::text).collect(),
                    done,
                    event.at_ms,
                ),
                CaptionBody::Clear => (u64::MAX, String::new(), true, event.at_ms),
            })
            .collect()
    }
}

const LINGER: Duration = Duration::from_millis(2500);

fn strip() -> (Strip<Sink>, Sink) {
    let sink = Sink::default();
    (Strip::new(sink.clone(), LINGER, &echo_ruby::Builtin), sink)
}

fn piece(anchor: u64, text: &str, done: bool, at: Instant) -> Piece {
    Piece {
        generation: 1,
        anchor,
        text: text.into(),
        done,
        at,
        face: Face::Shown,
    }
}

/// A hand-off at `handed` frames, heard 200 ms after it was sent at `sent_ms`.
fn handed(generation: u64, handed: u64, sent_ms: u64, at: Instant) -> Audio {
    Audio {
        position: Position {
            generation,
            received: handed + 50,
            handed,
            heard_ms: sent_ms + 200,
            sent_ms,
        },
        reset: Reason::Cut,
        at: Some(at),
        quiet: 0,
    }
}

fn line(line: u64, text: &str, done: bool, at_ms: u64) -> (u64, String, bool, u64) {
    (line, text.into(), done, at_ms)
}

#[tokio::test]
async fn text_waits_for_the_audio_received_with_it_then_shows_at_hand_off_plus_delay() {
    let (mut strip, sink) = strip();
    let start = Instant::now();
    strip.audio(handed(1, 0, 1000, start), start).await;
    strip.piece(piece(10, "Hello", false, start)).await;
    strip.audio(handed(1, 10, 1200, start), start).await;
    assert_eq!(sink.take(), []);
    let later = start + Duration::from_millis(220);
    strip.audio(handed(1, 11, 1220, later), later).await;
    assert_eq!(sink.take(), [line(0, "Hello", false, 1420)]);
    assert_eq!(strip.linger_due(), Some(later + LINGER));
}

#[tokio::test]
async fn sentences_end_at_terminators_and_each_update_replaces_the_whole_line() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    for (anchor, text) in [
        (0, "Hello."),
        (1, " The Moon is 3.5"),
        (2, " days"),
        (3, " away? 今日は。"),
    ] {
        strip.piece(piece(anchor, text, false, now)).await;
    }
    strip
        .piece(piece(4, "Hello. The Moon is 3.5 days away? 今日は。", true, now))
        .await;
    strip.audio(handed(1, 2, 0, now), now).await;
    assert_eq!(
        sink.take(),
        [
            line(0, "Hello.", false, 200),
            line(0, "Hello.", true, 200),
            line(1, "The Moon is 3.5", false, 200),
        ]
    );
    strip.audio(handed(1, 5, 60, now), now).await;
    assert_eq!(
        sink.take(),
        [
            line(1, "The Moon is 3.5 days", false, 260),
            line(1, "The Moon is 3.5 days away?", true, 260),
            line(2, "今日は。", true, 260),
        ]
    );
}

#[tokio::test]
async fn a_done_alone_shows_its_text_and_a_long_sentence_splits_at_a_space() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.piece(piece(0, "Fine.", true, now)).await;
    let long = format!("{} tail", "word ".repeat(110));
    strip.piece(piece(1, &long, false, now)).await;
    strip.audio(handed(1, 2, 0, now), now).await;
    let events = sink.take();
    assert_eq!(events[0], line(0, "Fine.", true, 200));
    assert_eq!((events[1].0, events[1].2), (1, true));
    assert!(events[1].1.len() <= MAX_LINE_BYTES && events[1].1.ends_with("word"));
    assert_eq!(events[2], line(2, &format!("{} tail", "word ".repeat(8)), false, 200));
}

#[tokio::test]
async fn a_cut_clears_at_once_and_text_from_before_it_never_shows() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.piece(piece(0, "A long story", false, now)).await;
    strip.piece(piece(30, " about a keeper", false, now)).await;
    strip.audio(handed(1, 1, 0, now), now).await;
    assert_eq!(sink.take(), [line(0, "A long story", false, 200)]);
    let cut = now + Duration::from_millis(100);
    strip.audio(handed(2, 1, 0, now), cut).await;
    assert_eq!(sink.take(), [(u64::MAX, String::new(), true, 100)]);
    // A piece the voice loop sent before the cut arrives after it.
    strip.piece(piece(40, " and the sea", false, now)).await;
    strip.audio(handed(2, 60, 500, cut), cut).await;
    assert_eq!(sink.take(), []);
    strip
        .piece(Piece {
            generation: 2,
            anchor: 60,
            text: "Sure.".into(),
            done: false,
            at: cut,
            face: Face::Shown,
        })
        .await;
    strip.audio(handed(2, 61, 520, cut), cut).await;
    assert_eq!(sink.take(), [line(1, "Sure.", false, 720)]);
    strip.settled(cut).await;
    strip.end(cut).await;
    let rows = strip.take_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["cleared"], json!(["cut", "end"]));
    assert_eq!(
        (rows[0]["lines"].clone(), rows[0]["pieces"].clone()),
        (json!(2), json!(4))
    );
}

#[tokio::test]
async fn linger_clears_after_the_last_hand_off_and_closes_the_reply_row() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.piece(piece(0, "Bye.", true, now)).await;
    let shown = now + Duration::from_millis(30);
    strip.audio(handed(1, 1, 5000, shown), shown).await;
    strip.settled(shown).await;
    assert_eq!(sink.take(), [line(0, "Bye.", true, 5200)]);
    assert_eq!(strip.take_rows().len(), 0);
    strip.linger(shown + LINGER - Duration::from_millis(1)).await;
    assert_eq!(sink.take(), []);
    strip.linger(shown + LINGER).await;
    assert_eq!(sink.take(), [(u64::MAX, String::new(), true, 7700)]);
    assert_eq!(strip.linger_due(), None);
    assert_eq!(
        strip.take_rows(),
        [json!({"lines":1,"pieces":1,"dropped":0,"annotated":0,"lang":["und"],
            "lead_ms":{"p50":30,"max":30},"taken":true,"cleared":["linger"]})]
    );
}

#[tokio::test]
async fn mute_and_covering_screens_clear_and_hide_text_until_the_face_returns() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.piece(piece(0, "One", false, now)).await;
    strip.audio(handed(1, 1, 0, now), now).await;
    strip.face(Face::Muted, now).await;
    assert_eq!(
        sink.take(),
        [line(0, "One", false, 200), (u64::MAX, String::new(), true, 0)]
    );
    strip.piece(piece(1, "Two", false, now)).await;
    strip.audio(handed(1, 2, 20, now), now).await;
    strip.face(Face::Hidden, now).await;
    assert_eq!(sink.take(), []);
    strip.face(Face::Shown, now).await;
    strip.piece(piece(2, " three", false, now)).await;
    strip.audio(handed(1, 3, 40, now), now).await;
    // What was said while the face was covered is gone.
    assert_eq!(sink.take(), [line(2, "three", false, 240)]);
    strip.face(Face::Hidden, now).await;
    strip.end(now).await;
    assert_eq!(strip.take_rows()[0]["cleared"], json!(["mute", "hidden"]));
}

/// The strip learns of a mute only from the hand-offs, after the face is
/// back: what was handed while muted never shows, nor joins what follows.
#[tokio::test]
async fn words_handed_while_muted_never_show_nor_join_the_words_after_them() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.piece(piece(0, "Before. ", false, now)).await;
    let mut audio = handed(1, 1, 0, now);
    strip.audio(audio, now).await;
    strip.piece(piece(1, "Muted words", false, now)).await;
    strip.piece(piece(2, " and after.", false, now)).await;
    audio.handed(handed(1, 2, 20, now).position, Face::Muted, now);
    audio.handed(handed(1, 3, 40, now).position, Face::Shown, now);
    strip.audio(audio, now).await;
    assert_eq!(
        sink.take(),
        [line(0, "Before.", true, 200), line(2, "and after.", false, 240)]
    );
}

#[tokio::test]
async fn an_untaken_event_is_counted_as_dropped_and_a_late_transcript_shows_at_settle() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    strip.dropped(2);
    *sink.full.lock().unwrap() = true;
    strip.piece(piece(0, "Lost", false, now)).await;
    strip.audio(handed(1, 1, 0, now), now).await;
    *sink.full.lock().unwrap() = false;
    // Text that arrives after all its audio waits for the reply's end.
    strip.piece(piece(1, " found.", false, now)).await;
    strip.piece(piece(2, "Lost found.", true, now)).await;
    strip.audio(handed(1, 1, 20, now), now).await;
    assert_eq!(sink.take(), []);
    strip.settled(now).await;
    assert_eq!(
        sink.take(),
        [line(0, "Lost found.", false, 220), line(0, "Lost found.", true, 220)]
    );
    strip.end(now).await;
    let row = &strip.take_rows()[0];
    assert_eq!((row["dropped"].clone(), row["taken"].clone()), (json!(3), json!(true)));
    assert_eq!(row["cleared"], json!(["end"]));
}

/// Each line event's language and segments.
fn annotated(sink: &Sink) -> Vec<(u64, CaptionLang, Vec<CaptionSegment>)> {
    std::mem::take(&mut *sink.events.lock().unwrap())
        .into_iter()
        .filter_map(|event| match event.body {
            CaptionBody::Line {
                line, lang, segments, ..
            } => Some((line, lang, segments)),
            CaptionBody::Clear => None,
        })
        .collect()
}

fn ruby(text: &str, reading: &str) -> CaptionSegment {
    CaptionSegment::Ruby {
        text: text.into(),
        reading: reading.into(),
    }
}

fn bare(text: &str) -> CaptionSegment {
    CaptionSegment::Text { text: text.into() }
}

#[tokio::test]
async fn each_line_carries_its_language_and_readings_and_the_row_counts_its_last_form() {
    let (mut strip, sink) = strip();
    let now = Instant::now();
    // 今日 alone reads as Chinese; the whole sentence is Japanese.
    strip.piece(piece(0, "今日", false, now)).await;
    strip.piece(piece(1, "は家で。 Fine. ", false, now)).await;
    strip.piece(piece(2, "我爱Rust！", false, now)).await;
    strip.audio(handed(1, 3, 0, now), now).await;
    let lines = annotated(&sink);
    assert_eq!(
        lines[0],
        (0, CaptionLang::ZhHans, vec![ruby("今", "jīn"), ruby("日", "rì")])
    );
    assert_eq!(
        lines[1],
        (
            0,
            CaptionLang::Ja,
            vec![ruby("今日", "きょう"), bare("は"), ruby("家", "いえ"), bare("で。")]
        )
    );
    assert_eq!(lines[2], (1, CaptionLang::Und, vec![bare("Fine.")]));
    assert_eq!(lines.last().unwrap().1, CaptionLang::ZhHans);
    strip.end(now).await;
    let row = &strip.take_rows()[0];
    assert_eq!(
        (row["lines"].clone(), row["annotated"].clone(), row["lang"].clone()),
        (json!(3), json!(2), json!(["und", "ja", "zh-hans"]))
    );
}

#[tokio::test]
async fn with_readings_off_lines_are_bare_but_keep_their_language() {
    let sink = Sink::default();
    let mut strip = Strip::new(sink.clone(), LINGER, &echo_ruby::Bare);
    let now = Instant::now();
    strip.piece(piece(0, "안녕하세요, 같이 갈까요?", true, now)).await;
    strip.audio(handed(1, 1, 0, now), now).await;
    assert_eq!(
        annotated(&sink),
        [(0, CaptionLang::Ko, vec![bare("안녕하세요, 같이 갈까요?")])]
    );
    strip.end(now).await;
    let row = &strip.take_rows()[0];
    assert_eq!(
        (row["annotated"].clone(), row["lang"].clone()),
        (json!(0), json!(["ko"]))
    );
}

/// Pretends to read every line, with segments that do not spell it.
struct Wrong;

impl echo_ruby::Annotator for Wrong {
    fn annotate(&self, _: &str) -> (CaptionLang, Vec<CaptionSegment>) {
        (CaptionLang::Ja, vec![ruby("違う", "ちがう")])
    }
}

#[tokio::test]
async fn segments_that_do_not_spell_the_line_fall_back_to_its_bare_text() {
    let sink = Sink::default();
    let mut strip = Strip::new(sink.clone(), LINGER, &Wrong);
    let now = Instant::now();
    strip.piece(piece(0, "Kept as said.", true, now)).await;
    strip.audio(handed(1, 1, 0, now), now).await;
    assert_eq!(annotated(&sink), [(0, CaptionLang::Ja, vec![bare("Kept as said.")])]);
    assert!(spells(&[bare("ab"), ruby("c", "x")], "abc"));
    assert!(!spells(&[bare("ab")], "abc") && !spells(&[bare("abcd")], "abc"));
}
