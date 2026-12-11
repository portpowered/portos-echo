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
/// one `function_call_output`; no `response.create` while its response is
/// still going. The same item's `conversation.item.done`, Codex's own
/// hand-off, a message and a call with no id run nothing; malformed
/// arguments still get the tool's error output.
#[tokio::test(start_paused = true)]
async fn a_finished_call_to_the_voices_tool_runs_once() {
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
    assert_eq!(
        sent(&channel),
        [
            output("call_1", r#"{"shown":"wave"}"#),
            output("call_4", r#"{"error":"invalid_arguments"}"#)
        ]
    );
}

fn sent(channel: &Channel) -> Vec<Value> {
    let sent = channel.0.lock().unwrap();
    sent.iter().map(|sent| serde_json::from_str(sent).unwrap()).collect()
}

fn output(id: &str, output: &str) -> Value {
    json!({"type": "conversation.item.create",
        "item": {"type": "function_call_output", "call_id": id, "output": output}})
}

#[tokio::test(start_paused = true)]
async fn voice_stop_loop_client_tool() {
    let stops = crate::bridge_wake::cron::with_loop_fixture(async |_, timers, _, port, _| {
        let armed = timers
            .runner_tool(
                "start_loop",
                &json!({"label":"Alarm","every_seconds":5,"prompt":"Synthetic tick"}),
                Some(port.token()),
            )
            .unwrap()
            .unwrap()
            .content;
        assert_eq!(armed, json!({"id":"w_1","label":"Alarm","every":"5 s"}));
        let mut client = show_emotion(Arc::default());
        client.tools.extend(timers.client_tools());
        let names: Vec<_> = client.specs().into_iter().map(|spec| spec["name"].clone()).collect();
        assert_eq!(
            names,
            ["show_emotion", "set_timer", "list_wakes", "cancel_wake", "stop_loop"].map(Value::from)
        );
        let channel = Arc::new(Channel::default());
        let events: Arc<dyn EventChannel> = channel.clone();
        let mut realtime = Realtime::new(Some(events)).with_tools(&client);
        realtime.run_token = Some(port.token().clone());
        for item in [
            call("list_wakes", "list_1", "{}"),
            call("stop_loop", "stop_1", r#"{"id":"w_1"}"#),
            call("stop_loop", "stop_2", "{}"),
        ] {
            let event = json!({"type":"response.output_item.done","item":item}).to_string();
            assert!(realtime.server_event(Some(event), Instant::now()).is_empty());
            while realtime.running.join_next().await.is_some() {}
        }
        let expected_list = json!({"wakes":[{"id":"w_1","kind":"loop","label":"Alarm",
            "next":"06:50 Mon, Europe/London","state":"armed","armed_by":"runner"}]}); // lint-rules: allow-literal synthetic time fixture
        assert_eq!(
            sent(&channel),
            [
                output("list_1", &expected_list.to_string()),
                output("stop_1", r#"{"stopped":["w_1"]}"#),
                output("stop_2", r#"{"stopped":[]}"#),
            ]
        );
        assert_eq!(port.loop_hold(), None);
    })
    .await;
    assert_eq!(stops, [("w_1".into(), "voice".into())]);
    eprintln!("v2 list returned w_1; stop_1 returned [w_1]; stop_2 returned []; trace {stops:?}");
}

/// Device, 2026-12-08: "shake your head, then what is two plus two" showed
/// the shake and never said "four". Once the response that made the calls
/// is done, one `response.create` follows their outputs. None follows a
/// cancelled response, one that also called Codex's own tool, or a call that
/// ended first.
#[tokio::test(start_paused = true)]
async fn the_reply_follows_once_its_response_is_done_and_the_outputs_are_sent() {
    let channel = Arc::new(Channel::default());
    let events: Arc<dyn EventChannel> = channel.clone();
    let mut realtime = Realtime::new(Some(events)).with_tools(&show_emotion(Arc::default()));
    let item = |response: &str, id: &str| {
        json!({"type": "response.output_item.done", "response_id": response,
            "item": call("show_emotion", id, r#"{"name":"wave"}"#)})
    };
    let done = |response: &str, status: &str, names: &[&str]| {
        let output: Vec<_> = names
            .iter()
            .map(|name| json!({"type": "function_call", "name": name}))
            .collect();
        json!({"type": "response.done", "response": {"id": response, "status": status, "output": output}})
    };
    let (shown, create) = (r#"{"shown":"wave"}"#, json!({"type": "response.create"}));
    let mut expected = vec![output("call_1", shown), output("call_2", shown)];
    realtime.server_event(Some(item("resp_1", "call_1").to_string()), Instant::now());
    realtime.server_event(Some(item("resp_1", "call_2").to_string()), Instant::now());
    // Both outputs are sent; the response that made them is still going.
    while realtime.running.join_next().await.is_some() {}
    assert_eq!(sent(&channel), expected);
    let both = done("resp_1", "completed", &["show_emotion", "show_emotion"]);
    realtime.server_event(Some(both.to_string()), Instant::now());
    while realtime.running.join_next().await.is_some() {}
    expected.push(create.clone());
    assert_eq!(sent(&channel), expected);
    // Done before its tool ran: the output still goes first.
    let done_first = done("resp_5", "completed", &["show_emotion"]);
    realtime.server_event(Some(item("resp_5", "call_6").to_string()), Instant::now());
    realtime.server_event(Some(done_first.to_string()), Instant::now());
    while realtime.running.join_next().await.is_some() {}
    expected.extend([output("call_6", shown), create]);
    assert_eq!(sent(&channel), expected);
    for event in [
        item("resp_2", "call_3"),
        done("resp_2", "cancelled", &["show_emotion"]),
        item("resp_3", "call_4"),
        done("resp_3", "completed", &["show_emotion", "handoff_to_agent"]),
        item("resp_4", "call_5"),
    ] {
        realtime.server_event(Some(event.to_string()), Instant::now());
    }
    // The peer ends before the last response is done.
    realtime.server_event(None, Instant::now());
    realtime.server_event(
        Some(done("resp_4", "completed", &["show_emotion"]).to_string()),
        Instant::now(),
    );
    while realtime.running.join_next().await.is_some() {}
    expected.extend(["call_3", "call_4", "call_5"].map(|id| output(id, shown)));
    assert_eq!(sent(&channel), expected);
}

/// A reply follows a completed response that called the voice's own tool, so
/// that reply is still due, as after Codex's hand-off. No reply follows
/// `remain_silent` or a cancelled call.
#[tokio::test(start_paused = true)]
async fn the_reply_after_a_face_answers_the_speech() {
    use crate::bridge_vision::{Look, look, run, speech_scope};
    speech_scope(async {
        run(true);
        let mut realtime = Realtime::new(None).with_tools(&show_emotion(Arc::default()));
        let mut feed = |event: Value| {
            realtime.server_event(Some(event.to_string()), Instant::now());
            look().unwrap()
        };
        let response = |kind: &str, id: &str, status: &str, name: &str| {
            json!({"type": format!("response.{kind}"), "response": {"id": id, "status": status,
                "output": [{"type": "function_call", "name": name}]}})
        };
        // The camera holds frames only until a response starts; after one that
        // a reply follows, a commit is not new speech and holds nothing.
        let committed = json!({"type": "input_audio_buffer.committed"});
        assert_eq!(feed(committed.clone()), Look::Answering);
        for (id, status, name, after) in [
            ("resp_1", "completed", "handoff_to_agent", Look::Listening),
            ("resp_2", "completed", "show_emotion", Look::Listening),
            ("resp_3", "completed", "remain_silent", Look::Answering),
            ("resp_4", "cancelled", "show_emotion", Look::Answering),
        ] {
            assert_eq!(feed(response("created", id, "in_progress", name)), Look::Listening);
            assert_eq!(feed(response("done", id, status, name)), Look::Listening);
            assert_eq!(feed(committed.clone()), after, "after {id}");
        }
    })
    .await;
}
