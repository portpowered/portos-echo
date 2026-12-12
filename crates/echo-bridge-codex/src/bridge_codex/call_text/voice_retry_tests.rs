//! T1: a silent Live voice's retry on in-memory JSONL IO, fake peers and a
//! paused clock.
use super::{
    super::super::super::{
        MediaCall,
        call_tests::{Server, deadline, fixture, notification, options, read, write},
        fixture::voice,
    },
    super::tests::answer_then_start,
    VOICE_WAIT,
};
use crate::bridge_trace::Trace;
use echo_media::MediaPeer;
use serde_json::{Value, json};
use std::time::Duration;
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
    let (first, _silent) = voice(Some(spare));
    // Read only once the fresh peer's media connects.
    speaks.try_send([7; 320]).unwrap();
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
    assert_eq!(result.unwrap(), ([7; 320], VOICE_WAIT));
    assert_eq!(stop["method"], "thread/realtime/stop");
    assert_eq!(stop["params"], json!({"threadId":"thread-1"}));
    assert_eq!(retry["method"], "thread/realtime/start");
    // The retry differs from the silent start only in the answer, which it
    // speaks as plain sentences: no markdown, no link targets.
    let (first, again) = (
        start["params"]["initialItems"].as_array().unwrap(),
        retry["params"]["initialItems"].as_array().unwrap(),
    );
    assert_eq!((first.len(), &first[..2]), (again.len(), &again[..2]));
    assert!(
        first[2]["text"]
            .as_str()
            .unwrap()
            .ends_with(super::super::tests::ANSWER)
    );
    let spoken = again[2]["text"].as_str().unwrap();
    assert_ne!(first[2], again[2]);
    assert!(
        ["#", "**", "|", "- ", "://", "```"]
            .iter()
            .all(|marker| !spoken.contains(marker)),
        "{spoken}"
    );
    assert_eq!(start["params"]["transport"]["sdp"], "fixture-offer");
    assert_eq!(retry["params"]["transport"]["sdp"], "retry-offer");
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
            json!(["call.voice_retry", null]),
            json!(["call.realtime_start_sent", "voice_retry"]),
            json!(["call.answer_received", null]),
            json!(["call.answer_applied", null]),
        ]
    );
}

/// dev.70 on the Echo: after a 40 s agent turn a voice spoke about 10 s after
/// it started. A voice whose first sound comes 10 s after its media connects
/// is played, not stopped and started again, and its first audio is traced.
#[tokio::test(start_paused = true)]
async fn a_live_voice_first_heard_after_ten_seconds_is_played_not_restarted() {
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
        tokio::time::sleep(Duration::from_secs(10)).await;
        // A restarted voice's peer is gone: its late frame goes nowhere.
        let _ = slow.send([4096; 320]).await;
    };
    let remote = async {
        answer_then_start(&mut server).await;
        // The old 6 s wait stopped the voice here, before it spoke.
        timeout(Duration::from_millis(9_500), read(&mut server)).await.is_err()
    };
    let (result, (), quiet) = tokio::join!(client, speak, remote);
    assert!(quiet, "the slow voice was stopped and started again");
    assert_eq!(result.unwrap(), Some(([4096; 320], Duration::from_secs(10))));
    let written = std::fs::read_to_string(&path).unwrap();
    let audio = written.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let audio: Vec<Value> = audio.filter(|row| row["event"] == "call.voice_first_audio").collect();
    assert_eq!(audio.len(), 1);
    assert_eq!(
        (&audio[0]["attempt"], &audio[0]["ms_after_answer"]),
        (&json!(1), &json!(10_000))
    );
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
        Ok::<_, crate::Error>(())
    };
    let remote = async {
        answer_then_start(&mut server).await;
        stop_then_start(&mut server).await;
        // Nothing more is asked of the app server while the call stays up.
        timeout(Duration::from_secs(50), read(&mut server)).await.is_err()
    };
    let (result, quiet) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert!(quiet);
    assert_eq!(
        voice_rows(&path),
        [
            json!(["call.answer_applied", null]),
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
