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

/// The call's `oai-events` channel, recording what the call sends.
#[derive(Default)]
struct Channel(std::sync::Mutex<Vec<String>>);

impl echo_media::EventChannel for Channel {
    fn max_message(&self) -> usize {
        echo_media::DEFAULT_MAX_MESSAGE
    }
    fn send_event(&self, event: String) -> echo_media::EventFuture {
        let kind = serde_json::from_str::<Value>(&event).unwrap()["type"].clone();
        self.0.lock().unwrap().push(kind.as_str().unwrap().to_owned());
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// A realtime (v2) text start sends its text and its reply request at once;
/// held for the camera view, only the text goes and the request waits.
#[tokio::test(start_paused = true)]
async fn a_realtime_text_start_holds_its_reply_only_when_asked() {
    let (mut io, _server) = fixture();
    let both = ["conversation.item.create", "response.create"];
    for (hold, sent) in [(super::TextReply::Now, &both[..]), (super::TextReply::Hold, &both[..1])] {
        let mut call = Call::new(&mut io);
        call.first_text = Some("synthetic typed question".into());
        call.text_reply = hold;
        let channel = Channel::default();
        assert_eq!(call.realtime_text_turn(&channel).await, Ok(()));
        assert_eq!(*channel.0.lock().unwrap(), sent);
        let held = hold == super::TextReply::Hold;
        assert_eq!(call.text_reply == super::TextReply::Held, held);
    }
}
