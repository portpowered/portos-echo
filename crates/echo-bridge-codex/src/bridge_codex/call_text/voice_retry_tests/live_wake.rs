//! T1: a wake on a Live voice, with the timings measured on the Echo
//! (dev.55): a reply's tail of about 600 ms after `turn.done`, and first
//! audio 1.4 to 2.2 s after a speech request.
use super::*;
use crate::bridge_codex::call_text::live_wake::{OUTPUT_QUIET, WAKE_REPLY_WAIT};

/// A wake waits until the voice's last reply frame is [`OUTPUT_QUIET`] old:
/// the measured 600 ms tail still holds it, the quiet second releases it.
/// A wake whose reply starts within 2.2 s is not asked for again; a wake
/// the voice leaves silent gets exactly one more speech request after
/// [`WAKE_REPLY_WAIT`], with its trace row. WebRTC's silent frames between
/// replies neither hold a wake nor answer one (dev.56: they held every tick).
#[tokio::test(start_paused = true)]
async fn a_live_wake_waits_for_quiet_output_and_is_asked_for_once_more() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, mut server) = fixture();
    let (peer, frames) = voice(None);
    frames.try_send([7_000; 320]).unwrap();
    let client = async {
        let mut call = MediaCall::new(&mut io, peer);
        call.call.setup_trace = Some(Trace::open(&path, "api_key").unwrap());
        call.open_with_text("synthetic typed request");
        call.start(&options(), vec![], deadline()).await?;
        call.text_turn_opened().await?;
        let heard = next_frame(&mut call).await?;
        assert_eq!(call.wake_quiet(), Some(heard + OUTPUT_QUIET));
        tokio::time::advance(Duration::from_millis(600)).await;
        assert_eq!(call.wake_quiet(), Some(heard + OUTPUT_QUIET));
        tokio::time::advance(Duration::from_millis(400)).await;
        assert_eq!(call.wake_quiet(), None);
        // Answered at 2.2 s: no second request.
        let spoken = Instant::now();
        call.call.wake_spoken("Wake marker");
        let answered = next_frame(&mut call).await?;
        assert_eq!(answered - spoken, Duration::from_millis(2_200));
        // Left silent: one request at the wait, none after.
        call.call.wake_spoken("Wake marker");
        let end = Instant::now() + WAKE_REPLY_WAIT * 2;
        while let Ok(event) = timeout_at(end, call.next()).await {
            if let Some(frame) = event?.into_parts().1 {
                assert_eq!((frame, call.wake_quiet()), ([0; 320], None));
            }
        }
        Ok::<_, crate::Error>(())
    };
    let remote = async {
        answer_then_start(&mut server).await;
        tokio::time::sleep(Duration::from_millis(1_000 + 2_200)).await;
        frames.try_send([8_000; 320]).unwrap();
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        frames.try_send([0; 320]).unwrap();
        // The agent-first voice was asked for its answer as it connected.
        speech_requested(&mut server).await;
        let retry = read(&mut server).await;
        let asked = Instant::now();
        write(&mut server, json!({"id":retry["id"],"result":{}})).await;
        let quiet = timeout(WAKE_REPLY_WAIT / 2, read(&mut server)).await.is_err();
        (retry, asked, quiet)
    };
    let started = Instant::now();
    let (result, (retry, asked, quiet)) = tokio::join!(client, remote);
    assert_eq!(result, Ok(()));
    assert_eq!(retry["method"], "thread/realtime/appendSpeech");
    assert_eq!(retry["params"], json!({"threadId":"thread-1","text":"Wake marker"}));
    assert_eq!(asked - started, Duration::from_millis(1_000 + 2_200) + WAKE_REPLY_WAIT);
    assert!(quiet);
    let written = std::fs::read_to_string(&path).unwrap();
    let retries: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "call.wake_retry")
        .map(|row| json!([row["wait_ms"], row["sent"]]))
        .collect();
    assert_eq!(retries, [json!([10_000, true])]);
    assert!(!written.contains("Wake marker"));
}

/// Each speaking wake's `call.wake_heard` row counts what the voice sent
/// until the next speaking wake or the call's close, numbers only: a wake
/// answered silently has replies but no audible frame (dev.60's tick 3 left
/// no row to tell). WebRTC silence counts as a frame, never as audible.
#[tokio::test(start_paused = true)]
async fn each_speaking_wake_traces_what_the_voice_sent_after_it() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let (mut io, _server) = fixture();
    let mut call = MediaCall::new(&mut io, voice(None).0);
    call.call.setup_trace = Some(Trace::open(&path, "api_key").unwrap());
    call.call.wake_spoken("Wake marker");
    call.call.agent_first.live_wake.frame(&[0; 320]);
    tokio::time::advance(Duration::from_millis(2_200)).await;
    call.call.agent_first.live_wake.frame(&[8_000; 320]);
    let done = crate::bridge_codex::Event::ReplyDone {
        text: "Tick one".into(),
    };
    call.call.agent_first.live_wake.event(&done);
    call.call.wake_heard().unwrap();
    call.call.wake_spoken("Wake marker");
    tokio::time::advance(WAKE_REPLY_WAIT).await;
    call.call.rx_levels().unwrap();
    let fields = [
        "ms",
        "frames",
        "audible_frames",
        "first_audible_ms",
        "replies_done",
        "reply_chars",
    ];
    let written = std::fs::read_to_string(&path).unwrap();
    let heard: Vec<Value> = written
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "call.wake_heard")
        .map(|row| fields.iter().map(|field| row[*field].clone()).collect())
        .collect();
    assert_eq!(
        heard,
        [json!([2_200, 2, 1, 2_200, 1, 8]), json!([10_000, 0, 0, null, 0, 0])]
    );
    assert!(!written.contains("Wake marker") && !written.contains("Tick one"));
}

/// dev.57: only a turn the voice starts after a speaking wake and before
/// any sound (a loop tick it delegated; its tool call already ended the
/// wake's wait) owes its answer back. A delegation no wake waited on, such
/// as a screen action, one after the voice spoke, or one after a silent
/// wake's wait and re-request are over, does not.
#[tokio::test(start_paused = true)]
async fn only_a_delegated_speaking_wake_owes_its_answer() {
    let (mut io, _server) = fixture();
    let mut call = MediaCall::new(&mut io, voice(None).0);
    call.call.agent_first.live_wake.delegated("screen");
    call.call.wake_spoken("Loop tick");
    call.call.agent_first.live_wake.voiced(); // the voice's delegate tool call
    call.call.agent_first.live_wake.delegated("tick");
    call.call.wake_spoken("Loop tick");
    call.call.agent_first.live_wake.audio(Instant::now());
    call.call.agent_first.live_wake.delegated("spoken");
    call.call.wake_spoken("Loop tick");
    tokio::time::advance(WAKE_REPLY_WAIT * 2 + Duration::from_millis(1)).await;
    call.call.agent_first.live_wake.delegated("later");
    let wake = &mut call.call.agent_first.live_wake;
    let owed = ["screen", "tick", "tick", "spoken", "later"].map(|turn| wake.owed(turn));
    assert_eq!(owed, [false, true, false, false, false]);
}

async fn next_frame<R, W, P>(call: &mut MediaCall<'_, R, W, P>) -> Result<Instant, crate::Error>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    P: MediaPeer,
{
    loop {
        if call.next().await?.into_parts().1.is_some() {
            return Ok(Instant::now());
        }
    }
}
