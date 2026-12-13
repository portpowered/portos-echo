//! T1: a silent Live voice's retry on in-memory JSONL IO, fake peers and a
//! paused clock.
use super::{
    super::super::super::{
        MediaCall,
        call_tests::{Server, deadline, fixture, options, read, write},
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
/// asks that same voice to speak the answer, as plain sentences
/// (`thread/realtime/appendSpeech`), and it speaks. No voice is stopped or
/// started again.
#[tokio::test(start_paused = true)]
async fn a_silent_live_voice_is_asked_to_speak_the_answer_and_then_speaks() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (mut first, speaks) = voice(None);
    // The silent voice acted on the request instead: only its data channel shows it.
    let acted = [
        r#"{"type":"response.created"}"#,
        r#"{"type":"tool.call","text":"private"}"#,
    ];
    first.events = Some(Arc::new(Received(Mutex::new(acted.map(String::from).into()))));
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
        answer_then_start(&mut server).await;
        let speech = speech_requested(&mut server).await;
        speaks.send([4096; 320]).await.unwrap();
        speech
    };
    let (result, speech) = tokio::join!(client, remote);
    assert_eq!(result.unwrap(), ([4096; 320], VOICE_WAIT));
    assert_spoken_plain(&speech);
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_uplink", null]),
            json!(["call.voice_events", null]),
            json!(["call.voice_retry", null]),
            json!(["call.voice_first_audio", null]),
            json!(["call.voice_uplink", null]),
        ]
    );
    assert_attempt_rows(&path);
    // The retry's first sound, timed from the answer.
    assert_eq!(first_audio(&path), [(json!(2), json!(VOICE_WAIT.as_millis()))]);
}

/// The retry asks the live voice to speak the answer only, as plain
/// sentences: no markdown, no link targets.
fn assert_spoken_plain(speech: &Value) {
    assert_eq!(speech["method"], "thread/realtime/appendSpeech");
    assert_eq!(speech["params"]["threadId"], "thread-1");
    let spoken = speech["params"]["text"].as_str().unwrap();
    assert!(spoken.contains("Synthetic"), "{spoken}");
    let markers = ["#", "**", "|", "- ", "://", "```"];
    assert!(markers.iter().all(|marker| !spoken.contains(marker)), "{spoken}");
}

/// The silent attempt's data-channel events, and each attempt's uplink once:
/// the silent one at its end, the retry at its first sound.
fn assert_attempt_rows(path: &std::path::Path) {
    let events = rows(path, "call.voice_events");
    assert_eq!(
        events,
        [json!({"attempt":1,"types":{"response.created":1,"tool.call":1}})]
    );
    let uplink = rows(path, "call.voice_uplink")
        .iter()
        .map(|row| row["attempt"].clone())
        .collect::<Vec<_>>();
    assert_eq!(uplink, [json!(1), json!(2)]);
}

/// A voice whose first sound comes inside its wait is played, not started
/// again, and that sound is traced as the first attempt's.
#[tokio::test(start_paused = true)]
async fn a_live_voice_heard_inside_its_wait_is_played_and_traced() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (first, slow) = voice(None);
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

/// A voice silent again after it was asked to speak is not asked twice: the
/// call stays up, silent, for the run's response wait to end it (`no_response`).
#[tokio::test(start_paused = true)]
async fn a_voice_silent_after_its_retry_is_left_to_the_response_wait() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (first, _silent) = voice(None);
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
        speech_requested(&mut server).await;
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
            json!(["call.voice_silent", "retry"]),
        ]
    );
}

/// The fake app server: accept the request that the voice speak.
async fn speech_requested(server: &mut Server) -> Value {
    let speech = read(server).await;
    write(server, json!({"id":speech["id"],"result":{}})).await;
    speech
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
