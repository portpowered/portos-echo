//! T1: a text start's turn on in-memory JSONL IO and a paused clock.
use super::super::{
    Call,
    call_tests::{deadline, fixture, notification, options, read, thread, write},
};
use serde_json::{Value, json};

/// The v3 voice answers neither appended text nor a speakable append outside
/// its own turn, so a text start creates the call with its text as the
/// user's turn closing the Live history. The trace counts characters and
/// never holds the text.
#[tokio::test(start_paused = true)]
async fn text_start_opens_the_call_with_its_text_as_the_users_turn() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let text = "synthetic typed question";
    let client = async {
        let mut call = Call::new(&mut io);
        call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.first_text = Some(text.into());
        call.start(&options(), vec![], "fixture-offer", deadline()).await?;
        call.text_turn_opened()
    };
    let remote = async {
        thread(&mut server).await;
        let request = read(&mut server).await;
        notification(
            &mut server,
            "thread/realtime/sdp",
            json!({"threadId":"thread-1","sdp":"fixture-answer"}),
        )
        .await;
        write(&mut server, json!({"id":request["id"],"result":{}})).await;
        request
    };
    let (result, request) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert_eq!(request["method"], "thread/realtime/start");
    assert_eq!(
        request["params"]["initialItems"],
        json!([{"role":"developer","text":"Live prompt"},{"role":"user","text":text}])
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains(text));
    let rows: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["event"] == "call.text_sent" || row["event"] == "call.response_requested")
        .map(|row| json!([row["event"], row["chars"], row["via"]]))
        .collect();
    assert_eq!(
        rows,
        [
            json!(["call.text_sent", 24, "initial_items"]),
            json!(["call.response_requested", null, "call_start"])
        ]
    );
}
