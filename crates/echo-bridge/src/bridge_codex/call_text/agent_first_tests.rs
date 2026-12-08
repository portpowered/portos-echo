//! T1: a v3 text start's agent turn on in-memory JSONL IO and a paused clock.
use super::super::super::{
    Call, Event,
    call_tests::{Server, deadline, fixture, notification, options, read, thread, write},
};
use super::ANSWERED;
use serde_json::{Value, json};

const TEXT: &str = "synthetic typed request";
const ANSWER: &str = "synthetic agent answer";

/// The text runs as the agent's turn first; the voice starts after it with
/// the text and the answer closing its history. Nothing typed reaches the trace.
#[tokio::test(start_paused = true)]
async fn a_live_text_start_runs_the_agent_turn_before_the_voice_starts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = Call::new(&mut io);
        call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.first_text = Some(TEXT.into());
        call.prepare(&options(), vec![], deadline()).await?;
        assert_eq!(call.hold_live(&options(), "fixture-offer"), Ok(true));
        call.text_turn_opened()?;
        let mut seen = Vec::new();
        while call.agent_first.sdp.is_none() {
            seen.push(match call.next().await? {
                Event::TurnStarted { turn, .. } => format!("started {turn}"),
                Event::TurnCompleted { turn, answered, .. } => format!("completed {turn} {answered}"),
                _ => "other".into(),
            });
        }
        Ok::<_, crate::Error>((seen, call.take_agent_sdp()))
    };
    let (result, (turn, start)) = tokio::join!(client, answer_then_start(&mut server));
    let (seen, sdp) = result.unwrap();
    assert_eq!(seen, ["started turn-1", "other", "completed turn-1 true", "other"]);
    assert_eq!(sdp.as_deref(), Some("fixture-answer"));
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["input"], json!([{"type":"text","text":TEXT}]));
    assert_eq!(start["method"], "thread/realtime/start");
    assert_eq!(
        start["params"]["initialItems"],
        json!([
            {"role":"developer","text":"Live prompt"},
            {"role":"user","text":TEXT},
            {"role":"developer","text":format!("{ANSWERED}{ANSWER}")}
        ])
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains(TEXT) && !written.contains(ANSWER));
    assert_eq!(
        call_rows(&written),
        [
            json!(["call.realtime_start_held", null, null]),
            json!(["call.text_sent", 23, "agent_turn"]),
            json!(["call.agent_answered", 22, "completed"]),
            json!(["call.realtime_start_sent", null, null]),
            json!(["call.response_requested", null, "agent_answer"]),
            json!(["call.answer_received", null, null]),
        ]
    );
}

/// A call stopped while its agent turn runs interrupts the turn; there is
/// no voice to stop yet.
#[tokio::test(start_paused = true)]
async fn stopping_before_the_voice_starts_interrupts_the_agent_turn() {
    let (mut io, mut server) = fixture();
    let client = async {
        let mut call = Call::new(&mut io);
        call.first_text = Some(TEXT.into());
        call.prepare(&options(), vec![], deadline()).await?;
        assert_eq!(call.hold_live(&options(), "fixture-offer"), Ok(true));
        call.text_turn_opened()?;
        assert!(matches!(call.next().await?, Event::TurnStarted { .. }));
        call.stop(deadline()).await
    };
    let remote = async {
        thread(&mut server).await;
        let turn = read(&mut server).await;
        write(&mut server, json!({"id":turn["id"],"result":{"turn":{"id":"turn-1"}}})).await;
        let ids = json!({"threadId":"thread-1","turn":{"id":"turn-1"}});
        notification(&mut server, "turn/started", ids).await;
        let interrupt = read(&mut server).await;
        write(&mut server, json!({"id":interrupt["id"],"result":{}})).await;
        interrupt
    };
    let (result, interrupt) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert_eq!(interrupt["method"], "turn/interrupt");
    assert_eq!(interrupt["params"], json!({"threadId":"thread-1","turnId":"turn-1"}));
}

/// The fake app server: answer the agent turn, then accept the voice start.
pub(super) async fn answer_then_start(server: &mut Server) -> (Value, Value) {
    thread(server).await;
    let turn = read(server).await;
    write(server, json!({"id":turn["id"],"result":{"turn":{"id":"turn-1"}}})).await;
    let ids = json!({"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}});
    notification(server, "turn/started", ids.clone()).await;
    let item = json!({"type":"agentMessage","phase":"final_answer","text":ANSWER});
    notification(
        server,
        "item/completed",
        json!({"threadId":"thread-1","turnId":"turn-1","item":item}),
    )
    .await;
    notification(server, "turn/completed", ids).await;
    let start = read(server).await;
    write(server, json!({"id":start["id"],"result":{}})).await;
    notification(
        server,
        "thread/realtime/sdp",
        json!({"threadId":"thread-1","sdp":"fixture-answer"}),
    )
    .await;
    (turn, start)
}

/// The call events of a trace: name, chars and via or status.
fn call_rows(written: &str) -> Vec<Value> {
    written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"].as_str().is_some_and(|event| event.starts_with("call.")))
        .filter(|row| row["event"] != "call.thread_started")
        .map(|row| {
            json!([
                row["event"],
                row["chars"],
                row["via"].as_str().or(row["status"].as_str())
            ])
        })
        .collect()
}
