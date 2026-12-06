//! T1: a text start's first turn on in-memory JSONL IO and a paused clock.
use super::super::{
    Call, Phase,
    call_tests::{deadline, fixture, read, write},
};
use super::TEXT_REPLY_CUE;
use serde_json::{Value, json};

/// Appended text is only context to the v3 voice, so the typed text is
/// followed by a request that the voice speak; the trace counts characters
/// and never holds the text.
#[tokio::test(start_paused = true)]
async fn text_turn_appends_the_text_then_asks_the_voice_to_reply() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let text = "synthetic typed question";
    let client = async {
        let mut call = Call::new(&mut io);
        call.thread = Some("thread-1".into());
        call.phase = Phase::Active;
        call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.begin_text_turn(text, deadline()).await
    };
    let remote = async {
        let mut methods = Vec::new();
        for _ in 0..2 {
            let request = read(&mut server).await;
            methods.push((request["method"].clone(), request["params"].clone()));
            write(&mut server, json!({"id":request["id"],"result":{}})).await;
        }
        methods
    };
    let (result, methods) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert_eq!(
        methods,
        [
            (
                json!("thread/realtime/appendText"),
                json!({"threadId":"thread-1","role":"user","text":text})
            ),
            (
                json!("thread/realtime/appendSpeech"),
                json!({"threadId":"thread-1","text":TEXT_REPLY_CUE})
            ),
        ]
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains(text));
    let rows: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let events: Vec<_> = rows.iter().map(|row| row["event"].as_str().unwrap()).collect();
    assert_eq!(events, ["call.text_sent", "call.response_requested"]);
    assert_eq!(rows[0]["chars"], 24);
}
