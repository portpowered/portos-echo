use super::*;
use echo_screen_contract::caption::{CaptionBody, CaptionLang, CaptionSegment};
use std::sync::Mutex;

/// A screen that takes every event; while the test holds `busy`, the screen
/// is busy, as the server is while it publishes a frame.
#[derive(Clone, Default)]
struct Sink {
    events: Arc<Mutex<Vec<CaptionEvent>>>,
    busy: Arc<tokio::sync::Mutex<()>>,
}

impl CaptionSink for Sink {
    async fn send(&self, event: &CaptionEvent) -> echo_screen_server::CaptionSent {
        let _free = self.busy.lock().await;
        self.events.lock().unwrap().push(event.clone());
        echo_screen_server::CaptionSent {
            taken: 1,
            listening: true,
        }
    }
}

impl Sink {
    fn count(&self) -> usize {
        self.events.lock().unwrap().len()
    }

    /// Each event as `(line, text, done)`; a clear is `(None, "", true)`.
    fn shown(&self) -> Vec<(Option<u64>, String, bool)> {
        let events = self.events.lock().unwrap();
        events
            .iter()
            .map(|event| match &event.body {
                CaptionBody::Line {
                    line, segments, done, ..
                } => (Some(*line), segments.iter().map(CaptionSegment::text).collect(), *done),
                CaptionBody::Clear => (None, String::new(), true),
            })
            .collect()
    }
}

const SPOKEN: &str = "Zebrafish-synthetic-caption-7 swims.";
/// A Japanese reply, and every piece of its text and readings.
const SPOKEN_JA: &str = "今日は家で寿司を食べます。";
const JA_WORDS: [&str; 10] = ["今日", "家", "寿司", "食べ", "きょう", "いえ", "すし", "た", "は", "を"];

/// Let the caption task run until the screen has `count` events. The tests
/// run on a paused clock: each step moves it on 10 ms, so an event held for
/// its reading time can follow.
async fn until(sink: &Sink, count: usize) {
    for _ in 0..10_000 {
        if sink.count() >= count {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        sink.count() >= count,
        "the screen has {} events, not {count}",
        sink.count()
    );
}

/// An English reply, then a Japanese one that closes the first one's row.
async fn two_replies(sink: &Sink) {
    let mut position = Position {
        generation: 1,
        ..Position::default()
    };
    mark(position, Mark::Reset(Reset::End));
    piece(position, SPOKEN, false);
    (position.received, position.handed) = (4, 1);
    (position.heard_ms, position.sent_ms) = (640, 600);
    mark(position, Mark::Handed);
    until(sink, 1).await;
    piece(position, SPOKEN, true);
    mark(position, Mark::Settled);
    // The user's turn: the line stays.
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(sink.count(), 1);
    piece(position, SPOKEN_JA, true);
    (position.received, position.handed) = (8, 5);
    mark(position, Mark::Handed);
    mark(position, Mark::Settled);
    until(sink, 3).await;
}

/// The trace's `caption.reply` rows, once its bytes are checked to hold no
/// spoken text and no reading.
fn text_free_replies(path: &std::path::Path) -> Vec<serde_json::Value> {
    let text = String::from_utf8(std::fs::read(path).unwrap()).unwrap();
    for word in ["Zebrafish", "swims"].into_iter().chain(JA_WORDS) {
        assert!(!text.contains(word), "{text}");
    }
    text.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|row| row["event"] == "caption.reply")
        .collect()
}

fn row_has(row: &serde_json::Value, expected: &serde_json::Value) {
    for (key, value) in expected.as_object().unwrap() {
        assert_eq!(&row[key], value, "{key}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_task_shows_handed_text_and_writes_one_text_free_row_per_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let sink = Sink::default();
    let (_face, faces) = watch::channel(Face::Shown);
    let readings = readings(echo_config::CaptionReadings::Auto);
    let task = spawn(sink.clone(), faces, Duration::from_secs(60), readings, trace.clone());
    scope(Some(task), two_replies(&sink)).await;
    // Outside a caption scope, nothing is sent and nothing waits.
    piece(Position::default(), SPOKEN, false);
    let events = sink.events.lock().unwrap().clone();
    assert_eq!(events.len(), 4);
    // The sentence shows whole, at once: its audio was heard from 620 ms.
    assert_eq!((events[0].sent_ms, events[0].at_ms), (600, 600));
    assert!(matches!(
        &events[0].body,
        CaptionBody::Line {
            line: 0,
            done: true,
            ..
        }
    ));
    // The next reply's event replaces it; the call's end clears the last.
    assert_eq!(events[1].body, CaptionBody::Clear);
    let CaptionBody::Line { lang, segments, .. } = &events[2].body else {
        unreachable!("the Japanese line")
    };
    let readings = segments
        .iter()
        .filter(|segment| matches!(segment, CaptionSegment::Ruby { .. }))
        .count();
    assert_eq!((*lang, readings), (CaptionLang::Ja, 4));
    assert_eq!(events[3].body, CaptionBody::Clear);
    drop(trace);
    let replies = text_free_replies(&path);
    assert_eq!(replies.len(), 2);
    row_has(
        &replies[0],
        &serde_json::json!({"lines": 1, "pieces": 2, "dropped": 0, "annotated": 0,
            "lang": ["und"], "taken": true, "cleared": []}),
    );
    row_has(
        &replies[1],
        &serde_json::json!({"lines": 1, "annotated": 1, "lang": ["ja"], "cleared": ["end"]}),
    );
}

const BEFORE: &str = "Shown before mute.";
const HIDDEN: &str = "Hidden-while-muted words. ";
const AFTER: &str = "Shown after mute.";

fn quiet_trace() -> (tempfile::TempDir, std::path::PathBuf, Trace) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    (directory, path, trace)
}

fn task(sink: &Sink, faces: watch::Receiver<Face>, trace: &Trace) -> CaptionTask {
    let readings = readings(echo_config::CaptionReadings::Off);
    spawn(sink.clone(), faces, Duration::from_secs(60), readings, trace.clone())
}

/// One reply's first sentence, handed and shown; the position after it.
async fn shown_before(sink: &Sink) -> Position {
    let mut position = Position {
        generation: 1,
        ..Position::default()
    };
    mark(position, Mark::Reset(Reset::End));
    piece(position, &format!("{BEFORE} "), false);
    (position.received, position.handed) = (4, 1);
    mark(position, Mark::Handed);
    until(sink, 1).await;
    position
}

/// Words said and handed while muted, then the screen unmuted and the next
/// words said and handed, with no chance for the task to run in between.
fn muted_then_shown(face: &watch::Sender<Face>, mut position: Position, mute: bool) {
    if mute {
        face.send_replace(Face::Muted);
    }
    piece(position, HIDDEN, false);
    (position.received, position.handed) = (8, 5);
    mark(position, Mark::Handed);
    face.send_replace(Face::Shown);
    piece(position, AFTER, false);
    // On to where the next words are estimated to start.
    (position.received, position.handed) = (200, 197);
    mark(position, Mark::Handed);
}

fn never_hidden(sink: &Sink) {
    for (_, text, _) in sink.shown() {
        assert!(!text.contains("Hidden"), "{text}");
    }
}

/// The task lags behind mute, the hand-off of what is said while muted and
/// unmute: those words never show, and the words after them do.
#[tokio::test(start_paused = true)]
async fn words_handed_while_muted_never_show_when_the_task_lags_behind_unmute() {
    let (_directory, _path, trace) = quiet_trace();
    let sink = Sink::default();
    let (face, faces) = watch::channel(Face::Shown);
    let work = async {
        let position = shown_before(&sink).await;
        muted_then_shown(&face, position, true);
        until(&sink, 3).await;
    };
    scope(Some(task(&sink, faces, &trace)), work).await;
    never_hidden(&sink);
    assert_eq!(
        sink.shown(),
        [
            (Some(0), BEFORE.to_owned(), true),
            (None, String::new(), true),
            (Some(1), AFTER.to_owned(), true),
            (None, String::new(), true),
        ]
    );
}

/// The task applies the mute, then lags behind the hand-off of the muted
/// words and the unmute, whichever input it wakes on first.
#[tokio::test(start_paused = true)]
async fn an_unmute_seen_before_the_muted_hand_off_never_shows_the_muted_words() {
    for _ in 0..16 {
        let (_directory, _path, trace) = quiet_trace();
        let sink = Sink::default();
        let (face, faces) = watch::channel(Face::Shown);
        let work = async {
            let position = shown_before(&sink).await;
            face.send_replace(Face::Muted);
            until(&sink, 2).await;
            muted_then_shown(&face, position, false);
            until(&sink, 3).await;
        };
        scope(Some(task(&sink, faces, &trace)), work).await;
        never_hidden(&sink);
        assert_eq!(
            sink.shown(),
            [
                (Some(0), BEFORE.to_owned(), true),
                (None, String::new(), true),
                (Some(1), AFTER.to_owned(), true),
                (None, String::new(), true),
            ]
        );
    }
}

/// The pacer may hold what is said while muted until after the unmute: those
/// words never show even though their audio is handed with the face shown.
#[tokio::test(start_paused = true)]
async fn words_said_while_muted_never_show_when_their_audio_is_handed_after_unmute() {
    let (_directory, _path, trace) = quiet_trace();
    let sink = Sink::default();
    let (face, faces) = watch::channel(Face::Shown);
    let work = async {
        let mut position = shown_before(&sink).await;
        face.send_replace(Face::Muted);
        until(&sink, 2).await;
        piece(position, HIDDEN, false);
        position.received = 8;
        face.send_replace(Face::Shown);
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        piece(position, AFTER, false);
        (position.received, position.handed) = (200, 197);
        mark(position, Mark::Handed);
        until(&sink, 3).await;
    };
    scope(Some(task(&sink, faces, &trace)), work).await;
    never_hidden(&sink);
    assert_eq!(
        sink.shown(),
        [
            (Some(0), BEFORE.to_owned(), true),
            (None, String::new(), true),
            (Some(1), AFTER.to_owned(), true),
            (None, String::new(), true),
        ]
    );
}

/// Mute's clear reaches a screen that is busy when it is sent: the task
/// waits for the screen, the voice path never does, and nothing counts as
/// dropped.
#[tokio::test(start_paused = true)]
async fn a_clear_sent_while_the_screen_is_busy_arrives_once_it_is_free() {
    let (_directory, path, trace) = quiet_trace();
    let sink = Sink::default();
    let (face, faces) = watch::channel(Face::Shown);
    let work = async {
        let mut position = shown_before(&sink).await;
        let busy = sink.busy.lock().await;
        face.send_replace(Face::Muted);
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        // The voice path goes on while the caption task waits.
        for frame in 0..32 {
            position.received += 1;
            position.handed += 1;
            piece(position, "x", false);
            mark(position, Mark::Handed);
            assert_eq!(sink.count(), 1, "frame {frame}");
        }
        drop(busy);
        until(&sink, 2).await;
    };
    scope(Some(task(&sink, faces, &trace)), work).await;
    assert_eq!(
        sink.shown(),
        [(Some(0), BEFORE.to_owned(), true), (None, String::new(), true)]
    );
    drop(trace);
    let replies = text_free_replies(&path);
    assert_eq!(replies.len(), 1);
    row_has(
        &replies[0],
        &serde_json::json!({"dropped": 0, "taken": true, "cleared": ["mute"]}),
    );
}
