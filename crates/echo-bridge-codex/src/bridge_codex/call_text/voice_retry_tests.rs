//! T1: a silent Live voice's retry on in-memory JSONL IO, fake peers and a
//! paused clock.
use super::{
    super::super::super::{
        MediaCall,
        call_tests::{Server, deadline, fixture, notification, options, read, write},
        fixture::{Received, voice},
    },
    super::tests::answer_then_start,
    VOICE_WAIT,
};
use crate::bridge_trace::Trace;
use echo_media::MediaPeer;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::{Instant, timeout, timeout_at};

#[path = "voice_retry_tests/live_wake.rs"]
mod live_wake;
#[path = "voice_retry_tests/silent_frames.rs"]
mod silent_frames;

/// The voice stays silent for the wait after its media connects; the bridge
/// stops it and starts it once more on a fresh peer, with the answer as plain
/// sentences, and that voice speaks.
#[tokio::test(start_paused = true)]
async fn a_silent_live_voice_is_started_once_more_and_then_speaks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, speaks) = voice(None);
    let (mut first, _silent) = voice(Some(spare));
    // The silent voice acted on the request instead: only its data channel shows it.
    let acted = [
        r#"{"type":"response.created"}"#,
        r#"{"type":"tool.call","text":"private"}"#,
    ];
    first.events = Some(Arc::new(Received(Mutex::new(acted.map(String::from).into()))));
    // Read only once the fresh peer's media connects.
    speaks.try_send([4096; 320]).unwrap();
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let opened = Instant::now();
        loop {
            if let (_, Some(frame)) = call.next().await?.into_parts() {
                return Ok::<_, crate::Error>((frame, Instant::now() - opened));
            }
        }
    };
    let remote = async {
        let (_, start) = answer_then_start(&mut server).await;
        let (stop, retry) = stop_then_start(&mut server).await;
        (start, stop, retry)
    };
    let (result, (start, stop, retry)) = tokio::join!(client, remote);
    assert_eq!(result.unwrap(), ([4096; 320], VOICE_WAIT));
    assert_eq!(stop["method"], "thread/realtime/stop");
    assert_eq!(stop["params"], json!({"threadId":"thread-1"}));
    assert_eq!(retry["method"], "thread/realtime/start");
    assert_answer_only(&start["params"]["initialItems"], &retry["params"]["initialItems"]);
    assert_eq!(start["params"]["transport"]["sdp"], "fixture-offer");
    assert_eq!(retry["params"]["transport"]["sdp"], "retry-offer");
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_uplink", null]),
            json!(["call.voice_events", null]),
            json!(["call.voice_retry", null]),
            json!(["call.realtime_start_sent", "voice_retry"]),
            json!(["call.answer_received", null]),
            json!(["call.answer_applied", null]),
            json!(["call.voice_first_audio", null]),
            json!(["call.voice_uplink", null]),
        ]
    );
    assert_attempt_rows(&path);
    // The retry's first sound, timed from the answer.
    assert_eq!(first_audio(&path), [(json!(2), json!(VOICE_WAIT.as_millis()))]);
}

/// The silent attempt's data-channel events, and each attempt's uplink once:
/// the silent one at its end, the retry at its first sound.
fn assert_attempt_rows(path: &std::path::Path) {
    let events = rows(path, "call.voice_events");
    assert_eq!(
        events,
        [json!({"attempt":1,"types":{"response.created":1,"tool.call":1},"fields":{}})]
    );
    let uplink = rows(path, "call.voice_uplink")
        .iter()
        .map(|row| row["attempt"].clone())
        .collect::<Vec<_>>();
    assert_eq!(uplink, [json!(1), json!(2)]);
}

/// The retry keeps the prompt and drops the user's request, which the silent
/// voice may have acted on; it speaks the answer only, as plain sentences: no
/// markdown, no link targets.
fn assert_answer_only(first: &Value, again: &Value) {
    let (first, again) = (first.as_array().unwrap(), again.as_array().unwrap());
    assert_eq!((first.len(), &first[1]["role"]), (3, &json!("user")));
    assert!(again.iter().all(|item| item["role"] != "user"), "{again:?}");
    assert_eq!((again.len(), &again[0]), (2, &first[0]));
    assert!(
        first[2]["text"]
            .as_str()
            .unwrap()
            .ends_with(super::super::tests::ANSWER)
    );
    let spoken = again[1]["text"].as_str().unwrap();
    assert!(
        spoken.contains("do not search, delegate or call a function"),
        "{spoken}"
    );
    let markers = ["#", "**", "|", "- ", "://", "```"];
    assert!(markers.iter().all(|marker| !spoken.contains(marker)), "{spoken}");
}

/// A voice whose first sound comes inside its wait is played, not started
/// again, and that sound is traced as the first attempt's.
#[tokio::test(start_paused = true)]
async fn a_live_voice_heard_inside_its_wait_is_played_and_traced() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, _spare) = voice(None);
    let (first, slow) = voice(Some(spare));
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let (opened, end) = (Instant::now(), Instant::now() + Duration::from_secs(30));
        while let Ok(event) = timeout_at(end, call.next()).await {
            if let (_, Some(frame)) = event?.into_parts() {
                return Ok::<_, crate::Error>(Some((frame, Instant::now() - opened)));
            }
        }
        Ok(None)
    };
    let speak = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        slow.send([4096; 320]).await.unwrap();
    };
    let (result, (), _) = tokio::join!(client, speak, answer_then_start(&mut server));
    assert_eq!(result.unwrap(), Some(([4096; 320], Duration::from_secs(5))));
    assert_eq!(first_audio(&path), [(json!(1), json!(5_000))]);
}

/// A voice silent again after its retry is not retried twice: the call stays
/// up, silent, for the run's response wait to end it (`no_response`).
#[tokio::test(start_paused = true)]
async fn a_voice_silent_after_its_retry_is_left_to_the_response_wait() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (spare, _still) = voice(None);
    let (first, _silent) = voice(Some(spare));
    let client = async {
        let mut call = MediaCall::new(&mut io, first);
        call.call.setup_trace = Some(crate::bridge_trace::Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let end = Instant::now() + Duration::from_secs(90);
        while let Ok(event) = timeout_at(end, call.next()).await {
            assert!(event?.into_parts().1.is_none());
        }
        Ok::<_, crate::Error>((call.take_unspoken(), call.take_unspoken()))
    };
    let remote = async {
        answer_then_start(&mut server).await;
        stop_then_start(&mut server).await;
        // Nothing more is asked of the app server while the call stays up.
        timeout(Duration::from_secs(50), read(&mut server)).await.is_err()
    };
    let (result, quiet) = tokio::join!(client, remote);
    // The answer no voice spoke is handed to the screen, once and plain.
    let (unspoken, again) = result.unwrap();
    assert!(unspoken.is_some_and(|text| text.contains("Synthetic") && !text.contains("**")));
    assert!(again.is_none() && quiet);
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_uplink", null]),
            json!(["call.voice_retry", null]),
            json!(["call.realtime_start_sent", "voice_retry"]),
            json!(["call.answer_received", null]),
            json!(["call.answer_applied", null]),
            json!(["call.voice_silent", "retry"]),
        ]
    );
}

/// The fake app server: stop the silent voice, then accept its new start.
async fn stop_then_start(server: &mut Server) -> (Value, Value) {
    let stop = read(server).await;
    write(server, json!({"id":stop["id"],"result":{}})).await;
    notification(server, "thread/realtime/closed", json!({"threadId":"thread-1"})).await;
    let retry = read(server).await;
    write(server, json!({"id":retry["id"],"result":{}})).await;
    let sdp = json!({"threadId":"thread-1","sdp":"retry-answer"});
    notification(server, "thread/realtime/sdp", sdp).await;
    (stop, retry)
}

/// The trace's `event` rows, with only their attempt and types.
fn rows(path: &std::path::Path, event: &str) -> Vec<Value> {
    let written = std::fs::read_to_string(path).unwrap();
    let rows = written.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    rows.filter(|row| row["event"] == event)
        .map(|row| json!({"attempt": row["attempt"], "types": row["types"]}))
        .collect()
}

/// Each `call.voice_first_audio` row's attempt and time after the answer.
fn first_audio(path: &std::path::Path) -> Vec<(Value, Value)> {
    let written = std::fs::read_to_string(path).unwrap();
    let rows = written.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    rows.filter(|row| row["event"] == "call.voice_first_audio")
        .map(|row| (row["attempt"].clone(), row["ms_after_answer"].clone()))
        .collect()
}

/// The trace's voice events from the first applied answer: name and `after`.
fn voice_rows(path: &std::path::Path) -> Vec<Value> {
    let written = std::fs::read_to_string(path).unwrap();
    let rows: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"].as_str().is_some_and(|event| event.starts_with("call.")))
        .map(|row| json!([row["event"], row["after"]]))
        .collect();
    let applied = rows.iter().position(|row| row[0] == "call.answer_applied").unwrap();
    rows[applied..].to_vec()
}
