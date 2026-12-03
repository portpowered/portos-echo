use super::*;
use echo_screen_contract::caption::{CaptionBody, CaptionLang, CaptionSegment};
use std::sync::Mutex;

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<CaptionEvent>>>);

impl CaptionSink for Sink {
    fn wanted(&self) -> Option<bool> {
        Some(true)
    }

    fn send(&self, event: &CaptionEvent) -> usize {
        self.0.lock().unwrap().push(event.clone());
        1
    }
}

impl Sink {
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

const SPOKEN: &str = "Zebrafish-synthetic-caption-7 swims.";
/// A Japanese reply, and every piece of its text and readings.
const SPOKEN_JA: &str = "今日は家で寿司を食べます。";
const JA_WORDS: [&str; 10] = ["今日", "家", "寿司", "食べ", "きょう", "いえ", "すし", "た", "は", "を"];

async fn until(sink: &Sink, count: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while sink.count() < count {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

/// An English reply, then a Japanese one that closes the first one's row.
async fn two_replies(sink: &Sink) {
    let mut position = Position {
        generation: 1,
        ..Position::default()
    };
    mark(position, Mark::Reset(Reason::End));
    piece(position, SPOKEN, false);
    (position.received, position.handed) = (4, 1);
    (position.heard_ms, position.sent_ms) = (640, 600);
    mark(position, Mark::Handed);
    until(sink, 1).await;
    piece(position, SPOKEN, true);
    mark(position, Mark::Settled);
    until(sink, 2).await;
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

#[tokio::test]
async fn the_task_shows_handed_text_and_writes_one_text_free_row_per_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let sink = Sink::default();
    let (_face, faces) = watch::channel(Face::Shown);
    let readings = readings(echo_config::CaptionReadings::Auto);
    let task = spawn(
        Box::new(sink.clone()),
        faces,
        Duration::from_secs(60),
        readings,
        trace.clone(),
    );
    scope(Some(task), two_replies(&sink)).await;
    // Outside a caption scope, nothing is sent and nothing waits.
    piece(Position::default(), SPOKEN, false);
    let events = sink.0.lock().unwrap().clone();
    assert_eq!(events.len(), 4);
    assert_eq!((events[0].sent_ms, events[0].at_ms), (600, 640));
    assert!(matches!(
        &events[1].body,
        CaptionBody::Line {
            line: 0,
            done: true,
            ..
        }
    ));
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
