use super::*;
use echo_screen_contract::caption::CaptionBody;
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

async fn until(sink: &Sink, count: usize) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while sink.count() < count {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn the_task_shows_handed_text_and_writes_one_text_free_row_per_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace.jsonl");
    let trace = Trace::open(&path, "api_key").unwrap();
    let sink = Sink::default();
    let (_face, faces) = watch::channel(Face::Shown);
    let task = spawn(Box::new(sink.clone()), faces, Duration::from_secs(60), trace.clone());
    scope(Some(task), async {
        let mut position = Position {
            generation: 1,
            ..Position::default()
        };
        mark(position, Mark::Reset(Reason::End));
        piece(position, SPOKEN, false);
        (position.received, position.handed) = (4, 1);
        (position.heard_ms, position.sent_ms) = (640, 600);
        mark(position, Mark::Handed);
        until(&sink, 1).await;
        piece(position, SPOKEN, true);
        mark(position, Mark::Settled);
        until(&sink, 2).await;
    })
    .await;
    // Outside a caption scope, nothing is sent and nothing waits.
    piece(Position::default(), SPOKEN, false);
    let events = sink.0.lock().unwrap().clone();
    assert_eq!(events.len(), 3);
    assert_eq!((events[0].sent_ms, events[0].at_ms), (600, 640));
    assert!(matches!(
        &events[1].body,
        CaptionBody::Line {
            line: 0,
            done: true,
            ..
        }
    ));
    assert_eq!(events[2].body, CaptionBody::Clear);
    drop(trace);
    let bytes = std::fs::read(&path).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("Zebrafish") && !text.contains("swims"), "{text}");
    let rows: Vec<serde_json::Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let replies: Vec<_> = rows.iter().filter(|row| row["event"] == "caption.reply").collect();
    assert_eq!(replies.len(), 1);
    let row = replies[0];
    for (key, value) in [
        ("lines", serde_json::json!(1)),
        ("pieces", serde_json::json!(2)),
        ("dropped", serde_json::json!(0)),
        ("annotated", serde_json::json!(0)),
        ("lang", serde_json::json!(["und"])),
        ("taken", serde_json::json!(true)),
        ("cleared", serde_json::json!(["end"])),
    ] {
        assert_eq!(row[key], value, "{key}");
    }
}
