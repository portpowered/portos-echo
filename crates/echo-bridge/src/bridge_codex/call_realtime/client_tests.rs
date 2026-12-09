//! T1: the voice's own tools on a realtime (v2) call, from its data channel.
use super::*;
use echo_media::{EventChannel, EventFuture};
use std::sync::Mutex;
use tokio::time::Instant;

/// The call's event channel; what the call sends back on it.
#[derive(Default)]
struct Channel(Mutex<Vec<String>>);

impl EventChannel for Channel {
    fn max_message(&self) -> usize {
        echo_media::DEFAULT_MAX_MESSAGE
    }

    fn send_event(&self, event: String) -> EventFuture {
        self.0.lock().unwrap().push(event);
        Box::pin(std::future::ready(Ok(true)))
    }
}

/// A `show_emotion` that records its arguments and answers as the screen would.
fn show_emotion(ran: Arc<Mutex<Vec<String>>>) -> Client {
    let spec = ToolSpec {
        name: "show_emotion".into(),
        description: "Make a face.".into(),
        input_schema: json!({"type": "object"}),
    };
    let run = move |arguments: String| {
        let output = match serde_json::from_str::<Value>(&arguments) {
            Ok(args) => json!({"shown": args["name"]}).to_string(),
            Err(_) => r#"{"error":"invalid_arguments"}"#.to_owned(),
        };
        ran.lock().unwrap().push(arguments);
        std::future::ready(output)
    };
    Client {
        tools: vec![ClientTool::new(spec, run)],
        handoff_image: Some("/private/vision/latest.jpg".into()),
    }
}

fn call(name: &str, id: &str, arguments: &str) -> Value {
    json!({"type": "function_call", "name": name, "call_id": id, "arguments": arguments})
}

#[test]
fn a_client_tool_is_a_realtime_function_tool() {
    let client = show_emotion(Arc::default());
    assert_eq!(
        client.specs(),
        [
            json!({"type": "function", "name": "show_emotion", "description": "Make a face.",
            "parameters": {"type": "object"}})
        ]
    );
    assert_eq!(client.handoff_image(), Some("/private/vision/latest.jpg"));
    assert_eq!(Client::default().specs(), Vec::<Value>::new());
}

/// A finished call to the voice's tool runs once and its output goes back as
/// one `function_call_output`, with no `response.create`: the face is the
/// answer. The same item's `conversation.item.done`, Codex's own hand-off, a
/// message and a call with no id run nothing; malformed arguments still get
/// the tool's error output.
#[tokio::test(start_paused = true)]
async fn a_finished_call_to_the_voices_tool_runs_once_and_asks_for_no_reply() {
    let (channel, ran) = (Arc::new(Channel::default()), Arc::default());
    let events: Arc<dyn EventChannel> = channel.clone();
    let mut realtime = Realtime::new(Some(events)).with_tools(&show_emotion(Arc::clone(&ran)));
    let wave = call("show_emotion", "call_1", r#"{"name":"wave"}"#);
    for (kind, item) in [
        ("conversation.item.done", wave.clone()),
        ("response.output_item.done", wave),
        ("response.output_item.done", call("handoff_to_agent", "call_2", "{}")),
        (
            "response.output_item.done",
            json!({"type": "message", "name": "show_emotion", "call_id": "call_3"}),
        ),
        (
            "response.output_item.done",
            json!({"type": "function_call", "name": "show_emotion"}),
        ),
        ("response.output_item.done", call("show_emotion", "call_4", "{wave")),
    ] {
        let event = json!({"type": kind, "item": item}).to_string();
        assert!(realtime.server_event(Some(event), Instant::now()).is_empty());
    }
    while realtime.running.join_next().await.is_some() {}
    assert_eq!(*ran.lock().unwrap(), [r#"{"name":"wave"}"#, "{wave"]);
    let sent: Vec<Value> = channel
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|sent| serde_json::from_str(sent).unwrap())
        .collect();
    let output = |id: &str, output: &str| {
        json!({"type": "conversation.item.create",
            "item": {"type": "function_call_output", "call_id": id, "output": output}})
    };
    assert_eq!(
        sent,
        [
            output("call_1", r#"{"shown":"wave"}"#),
            output("call_4", r#"{"error":"invalid_arguments"}"#)
        ]
    );
}

/// No reply follows a response that only called the voice's own tool, so it
/// is the answer the camera view waits for; Codex's hand-off is not.
#[tokio::test(start_paused = true)]
async fn a_response_that_only_shows_a_face_answers_the_speech() {
    use crate::bridge_vision::{Look, look, run, speech_scope};
    speech_scope(async {
        run(true);
        let mut realtime = Realtime::new(None).with_tools(&show_emotion(Arc::default()));
        let mut feed = |event: Value| {
            realtime.server_event(Some(event.to_string()), Instant::now());
            look().unwrap()
        };
        let response = |kind: &str, id: &str, name: &str| {
            json!({"type": format!("response.{kind}"),
                "response": {"id": id, "output": [{"type": "function_call", "name": name}]}})
        };
        assert_eq!(
            feed(json!({"type": "input_audio_buffer.speech_stopped"})),
            Look::Answering
        );
        assert_eq!(feed(response("created", "resp_1", "handoff_to_agent")), Look::Answering);
        assert_eq!(feed(response("done", "resp_1", "handoff_to_agent")), Look::Answering);
        assert_eq!(feed(response("created", "resp_2", "show_emotion")), Look::Answering);
        assert_eq!(feed(response("done", "resp_2", "show_emotion")), Look::Listening);
    })
    .await;
}
