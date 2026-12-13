//! T1: a v3 text start's agent turn on in-memory JSONL IO and a paused clock.
use super::super::super::{
    Call, Event, MediaCall,
    call_tests::{Server, deadline, fixture, notification, options, read, thread, write},
};
use serde_json::{Value, json};

const TEXT: &str = "synthetic typed request";
/// Markdown, as the agent writes it: the first voice gets it as written.
pub(super) const ANSWER: &str =
    "## Synthetic\n- agent **answer** at https://example.invalid/a\n| a | b |\n|---|---|\n| 1 | 2 |"; // lint-rules: allow-literal inert answer text, never dialed

/// The text runs as the agent's turn first; the voice starts after it with
/// the text closing its history and no answer in it: the answer is asked for
/// as speech once the media connects (`voice_retry`). Nothing typed reaches
/// the trace.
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
        assert_eq!(
            call.hold_live(&options(), "fixture-offer", tokio::time::Instant::now()),
            Ok(true)
        );
        call.text_turn_opened()?;
        let mut seen = Vec::new();
        while call.agent_first.sdp.is_none() {
            seen.push(seen_as(call.next().await?));
        }
        Ok::<_, crate::Error>((seen, call.take_agent_sdp()))
    };
    let (result, (turn, start)) = tokio::join!(client, answer_then_start(&mut server));
    let (seen, sdp) = result.unwrap();
    // The voice has a 6 s wait after each of its two asks and 5 s of slack.
    assert_eq!(
        seen,
        ["started turn-1", "other", "completed turn-1 true Some(17s)", "other"]
    );
    assert_eq!(sdp.as_deref(), Some("fixture-answer"));
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["input"], json!([{"type":"text","text":TEXT}]));
    assert!(
        asks_for_speech(&turn["params"]),
        "the answer is spoken: the turn asks for speakable prose"
    );
    assert_eq!(start["method"], "thread/realtime/start");
    assert_eq!(
        start["params"]["initialItems"],
        json!([{"role":"developer","text":"Live prompt"}, {"role":"user","text":TEXT}])
    );
    let written = std::fs::read_to_string(&path).unwrap();
    assert!(!written.contains(TEXT) && !written.contains(ANSWER));
    let mut rows = written.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let answered = rows.find(|row| row["event"] == "call.agent_answered").unwrap();
    let shape = ["headings", "list_items", "table_rows", "urls", "items"].map(|key| answered[key].as_u64().unwrap());
    assert_eq!((shape, &answered["truncated"]), ([1, 1, 3, 1, 2], &json!(false)));
    assert_eq!(
        call_rows(&written),
        [
            json!(["call.realtime_start_held", null, null]),
            json!(["call.text_sent", 23, "agent_turn"]),
            json!(["call.agent_answered", 90, "completed"]),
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
        assert_eq!(
            call.hold_live(&options(), "fixture-offer", tokio::time::Instant::now()),
            Ok(true)
        );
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

/// T3: an agent turn of a minute (paused clock), longer than the real peer's
/// negotiation deadline. The offer made before the turn has expired with its
/// peer, so the voice starts with a fresh peer's offer, answered by the local
/// Live fake; the media connects over loopback.
#[tokio::test]
async fn t3_a_voice_after_a_long_agent_turn_connects_on_a_fresh_offer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let config = echo_media::PeerConfig {
        interface_allowlist: vec![std::net::Ipv4Addr::LOCALHOST.into()],
        allow_loopback: true,
        ..echo_media::PeerConfig::default()
    };
    let peer = <echo_media::Peer as echo_media::MediaPeer>::create(config)
        .await
        .unwrap();
    let (mut io, mut server) = fixture();
    let (started, ready) = (tokio::sync::Notify::new(), tokio::sync::Notify::new());
    let client = async {
        let mut call = MediaCall::new(&mut io, peer);
        call.trace_setup(crate::bridge_trace::Trace::open(&path, "api_key").unwrap())?;
        call.call.first_text = Some(TEXT.into());
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        loop {
            tokio::select! {
                event = call.next() => if matches!(event?.control_event(), Some(Event::TurnStarted { .. })) {
                    started.notify_one();
                },
                () = ready.notified() => break,
            }
        }
        let mut states = echo_media::MediaPeer::states(&call.peer);
        let state = *states
            .wait_for(|state| *state != echo_media::PeerState::Connecting)
            .await
            .unwrap();
        Ok::<_, crate::Error>(state)
    };
    let result = tokio::select! {
        result = client => result,
        never = long_turn(&mut server, &started, &ready) => never,
    };
    assert_eq!(
        (voice_rows(&path), result),
        (
            vec![
                json!(["call.offer_renewing", null, 60]),
                json!(["call.realtime_start_sent", "offer_renewed", null]),
                json!(["call.answer_applied", null, null]),
            ],
            Ok(echo_media::PeerState::Connected)
        )
    );
}

/// The voice start's rows: event, `after` or `cause`, and the offer's age in s.
fn voice_rows(path: &std::path::Path) -> Vec<Value> {
    let events = [
        "call.offer_renewing",
        "call.realtime_start_sent",
        "call.answer_failed",
        "call.answer_applied",
    ];
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| events.contains(&row["event"].as_str().unwrap_or_default()))
        .map(|row| {
            let reason = row["after"].as_str().or(row["cause"].as_str());
            json!([row["event"], reason, row["offer_age_ms"].as_u64().map(|ms| ms / 1000)])
        })
        .collect()
}

/// A call event as the agent-first test lists it.
fn seen_as(event: Event) -> String {
    match event {
        Event::TurnStarted { turn, .. } => format!("started {turn}"),
        Event::TurnCompleted {
            turn,
            answered,
            voice_owed,
            ..
        } => format!("completed {turn} {answered} {voice_owed:?}"),
        _ => "other".into(),
    }
}

/// The fake app server: a minute-long agent turn, then the voice start's
/// offer answered by the Live fake, which it serves until it is connected.
/// A call that fails closes its IO, leaving its result to the client.
async fn long_turn(server: &mut Server, started: &tokio::sync::Notify, ready: &tokio::sync::Notify) -> ! {
    let thread = receive(server).await;
    let ids = json!({"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}});
    send(server, json!({"id":thread["id"],"result":{"thread":{"id":"thread-1"}}})).await;
    let turn = receive(server).await;
    send(server, json!({"id":turn["id"],"result":{"turn":{"id":"turn-1"}}})).await;
    send(server, json!({"method":"turn/started","params":ids.clone()})).await;
    // The turn's minute passes once the call has read its start.
    started.notified().await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(60)).await;
    tokio::time::resume();
    let item = json!({"type":"agentMessage","phase":"final_answer","text":"Synthetic answer."});
    let answer = json!({"threadId":"thread-1","turnId":"turn-1","item":item});
    send(server, json!({"method":"item/completed","params":answer})).await;
    send(server, json!({"method":"turn/completed","params":ids})).await;
    let start = receive(server).await;
    assert_eq!(start["method"], "thread/realtime/start");
    // The start on a renewed offer carries the text, never the answer: the
    // answer is asked for as speech once the media connects (`voice_retry`).
    let items = start["params"]["initialItems"].as_array().unwrap();
    assert!(
        items
            .iter()
            .all(|item| !item["text"].as_str().unwrap().contains("Synthetic answer."))
    );
    answer_live(server, &start, ready).await
}

/// The Live fake answers the voice start's offer and is served until it is
/// connected, and on.
async fn answer_live(server: &mut Server, start: &Value, ready: &tokio::sync::Notify) -> ! {
    let now = || tokio::time::Instant::now().into_std();
    let mut fake = echo_live::LivePeer::bind(([127, 0, 0, 1], 0).into(), now())
        .await
        .unwrap();
    let answer = fake
        .answer(start["params"]["transport"]["sdp"].as_str().unwrap())
        .await
        .unwrap();
    send(server, json!({"id":start["id"],"result":{}})).await;
    let sdp = json!({"threadId":"thread-1","sdp":answer});
    send(server, json!({"method":"thread/realtime/sdp","params":sdp})).await;
    loop {
        if fake.ready() {
            ready.notify_one();
        }
        step(&mut fake).await;
    }
}

async fn step(fake: &mut echo_live::LivePeer) {
    let now = || tokio::time::Instant::now().into_std();
    let next = tokio::time::Instant::from_std(fake.flush().await.unwrap());
    tokio::select! {
        result = fake.readable() => { result.unwrap(); fake.receive(now()).await.unwrap(); },
        () = tokio::time::sleep_until(next) => fake.timeout(now()).await.unwrap(),
    }
}

async fn receive(server: &mut Server) -> Value {
    let mut line = String::new();
    if tokio::io::AsyncBufReadExt::read_line(server, &mut line)
        .await
        .unwrap_or(0)
        == 0
    {
        std::future::pending::<()>().await;
    }
    serde_json::from_str(&line).unwrap()
}

async fn send(server: &mut Server, value: Value) {
    let line = format!("{value}\n");
    let _ = tokio::io::AsyncWriteExt::write_all(server.get_mut(), line.as_bytes()).await;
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

/// The turn's own developer context asks for a plain spoken answer.
fn asks_for_speech(params: &Value) -> bool {
    let rule = &params["additionalContext"]["spoken_answer"];
    let text = rule["value"].as_str().unwrap_or_default();
    let words = ["spoken", "plain", "tables", "URLs", "screen"];
    rule["kind"] == "application" && words.iter().all(|word| text.contains(word))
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
