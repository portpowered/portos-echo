//! T1: a realtime call's reply end follows its server audio, on a paused clock.
use super::*;
use std::collections::VecDeque;
use tokio::sync::{Mutex, mpsc};

/// The call's event channel as the server feeds it; sends are not used here.
struct Server(Arc<Mutex<mpsc::UnboundedReceiver<String>>>);

impl EventChannel for Server {
    fn max_message(&self) -> usize {
        echo_media::DEFAULT_MAX_MESSAGE
    }
    fn send_event(&self, _: String) -> echo_media::EventFuture {
        Box::pin(std::future::ready(Ok(true)))
    }
    fn recv_event(&self) -> EventRecv {
        let events = self.0.clone();
        Box::pin(async move { events.lock().await.recv().await })
    }
}

fn realtime() -> (Realtime, mpsc::UnboundedSender<String>) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Realtime::new(Some(Arc::new(Server(Arc::new(Mutex::new(rx)))))), tx)
}

fn names(events: VecDeque<Event>) -> Vec<&'static str> {
    events
        .into_iter()
        .map(|event| match event {
            Event::ReplyDone { .. } => "reply_done",
            Event::SpeechStarted => "speech_started",
            Event::SpeechStopped => "speech_stopped",
            Event::TurnStarted { .. } => "turn_started",
            Event::Transcript { .. } => "transcript",
            Event::Closed => "closed",
            _ => "other",
        })
        .collect()
}

fn done() -> Event {
    Event::ReplyDone { text: "fixture".into() }
}

fn turn() -> Event {
    Event::TurnStarted {
        thread: "thread-1".into(),
        turn: "turn-1".into(),
    }
}

fn server(kind: &str) -> String {
    serde_json::json!({"type": kind}).to_string()
}

/// An `output_audio_buffer` report for one response.
fn buffer(kind: &str, response: &str) -> String {
    serde_json::json!({"type": format!("output_audio_buffer.{kind}"), "response_id": response}).to_string()
}

const MS: Duration = Duration::from_millis(1);
const NONE: [&str; 0] = [];

/// The transcript ends while the server still sends audio: the end waits for
/// `output_audio_buffer.stopped` and the RTP tail, and keeps what came after
/// it in order. The playback start was read before the end was decided.
#[tokio::test(start_paused = true)]
async fn reply_end_waits_for_the_server_audio_and_its_tail() {
    let (mut call, tx) = realtime();
    let begun = Instant::now();
    tx.send(server("output_audio_buffer.started")).unwrap();
    tx.send(server("input_audio_buffer.speech_stopped")).unwrap();
    assert_eq!(names(call.control(done(), begun)), ["speech_stopped"]);
    assert_eq!(call.due(), Some(begun + MAX_HOLD));
    assert_eq!(names(call.control(turn(), begun)), NONE, "behind the held end");
    let stopped = begun + 400 * MS;
    assert_eq!(
        names(call.server_event(Some(server("output_audio_buffer.stopped")), stopped)),
        NONE
    );
    assert_eq!(call.due(), Some(stopped + AUDIO_TAIL));
    assert!(call.release_due(stopped + AUDIO_TAIL - MS).is_empty());
    assert_eq!(
        names(call.release_due(stopped + AUDIO_TAIL)),
        ["reply_done", "turn_started"]
    );
    assert_eq!(call.due(), None);
    // The next reply's audio already ended: only its tail is awaited.
    let next = stopped + 2 * AUDIO_TAIL;
    call.server_event(Some(server("output_audio_buffer.cleared")), next - 50 * MS);
    assert!(call.control(done(), next).is_empty());
    assert_eq!(call.due(), Some(next + 150 * MS));
}

/// The user's speech, the next reply or the call's close releases a held end at
/// once; with no audio reported the end waits only briefly; a v3 call never holds.
/// The user's speech start is the channel's: the sideband's copy is dropped.
#[tokio::test(start_paused = true)]
async fn speech_next_reply_or_silence_release_the_end() {
    let (mut call, _tx) = realtime();
    let now = Instant::now();
    assert!(call.control(done(), now).is_empty());
    assert_eq!(call.due(), Some(now + START_WAIT));
    assert!(call.control(Event::SpeechStarted, now).is_empty(), "relayed copy");
    let speech = Some(server("input_audio_buffer.speech_started"));
    assert_eq!(names(call.server_event(speech, now)), ["reply_done", "speech_started"]);
    assert!(call.control(done(), now).is_empty());
    let delta = Event::Transcript {
        role: "assistant".into(),
        text: "Next".into(),
        done: false,
    };
    assert_eq!(names(call.control(delta, now)), ["reply_done", "transcript"]);
    assert!(call.control(done(), now).is_empty());
    assert_eq!(names(call.release_due(now + START_WAIT)), ["reply_done"]);
    // The call's close comes after the reply's end it was held behind.
    assert!(call.control(done(), now).is_empty());
    assert_eq!(names(call.control(Event::Closed, now)), ["reply_done", "closed"]);
    // A started report extends the wait to the audio's end.
    assert!(call.control(done(), now).is_empty());
    call.server_event(Some(server("output_audio_buffer.started")), now + MS);
    assert_eq!(call.due(), Some(now + MS + MAX_HOLD));
    // The peer ended: nothing more is reported, so nothing waits.
    assert_eq!(names(call.server_event(None, now + 2 * MS)), ["reply_done"]);
    assert_eq!(names(call.control(done(), now + 2 * MS)), ["reply_done"]);
    let mut live = Realtime::default();
    assert_eq!(names(live.control(done(), now)), ["reply_done"]);
    assert_eq!(names(live.control(turn(), now)), ["turn_started"]);
    assert_eq!(names(live.control(Event::SpeechStarted, now)), ["speech_started"]);
}

/// The device bug of 2026-12-07: a barge cancels a reply, and its late end
/// reports (the transcript's end, the buffer's stop) arrive while the next,
/// short reply plays. They used to end that reply's wait ~400 ms before its
/// audio did, so its tail was discarded. Only its own stop and tail end it.
#[tokio::test(start_paused = true)]
async fn a_cancelled_replys_late_end_never_ends_the_next_reply() {
    let (mut call, _tx) = realtime();
    let begun = Instant::now();
    let at = |ms: u32| begun + ms * MS;
    call.server_event(Some(buffer("started", "resp_1")), at(0));
    let speech = Some(server("input_audio_buffer.speech_started"));
    assert_eq!(names(call.server_event(speech, at(1_000))), ["speech_started"]);
    call.server_event(Some(buffer("cleared", "resp_1")), at(1_000));
    // The next reply opens with its transcript, and its audio starts.
    call.server_event(Some(buffer("started", "resp_2")), at(3_000));
    let delta = Event::Transcript {
        role: "assistant".into(),
        text: "Next".into(),
        done: false,
    };
    assert_eq!(names(call.control(delta, at(3_000))), ["transcript"]);
    assert!(call.control(done(), at(3_600)).is_empty(), "late end");
    call.server_event(Some(buffer("stopped", "resp_1")), at(5_900));
    assert_eq!(call.due(), Some(at(3_600) + MAX_HOLD), "a stale stop ends nothing");
    // The new reply's own end, ahead of its audio, waits with the late one.
    assert!(call.control(done(), at(6_000)).is_empty());
    assert!(call.release_due(at(6_399)).is_empty());
    call.server_event(Some(buffer("stopped", "resp_2")), at(6_400));
    assert!(call.release_due(at(6_400) + AUDIO_TAIL - MS).is_empty());
    assert_eq!(
        names(call.release_due(at(6_400) + AUDIO_TAIL)),
        ["reply_done", "reply_done"]
    );
}

/// An 18 s reply, longer than `MAX_HOLD`: audible audio the server still
/// sends keeps its end waiting; then the stop and the tail end it. Silence
/// and the tail's own frames move nothing. A barge releases it at once.
#[tokio::test(start_paused = true)]
async fn a_reply_longer_than_the_cap_plays_whole() {
    let (mut call, tx) = realtime();
    let (audible, silent) = ([2_000_i16; 320], [0_i16; 320]);
    let begun = Instant::now();
    tx.send(server("output_audio_buffer.started")).unwrap();
    assert!(call.control(done(), begun).is_empty());
    let last = begun + Duration::from_secs(18);
    for second in 1..=18 {
        let at = begun + Duration::from_secs(second);
        assert!(call.release_due(at).is_empty(), "released at {second} s");
        call.audio(&audible, at);
        call.audio(&silent, at + MS);
    }
    assert_eq!(call.due(), Some(last + AUDIO_GAP));
    let stopped = last + 100 * MS;
    call.server_event(Some(server("output_audio_buffer.stopped")), stopped);
    call.audio(&audible, stopped + MS);
    assert_eq!(call.due(), Some(stopped + AUDIO_TAIL));
    assert_eq!(names(call.release_due(stopped + AUDIO_TAIL)), ["reply_done"]);
    // The user talks over the next long reply: its end goes at once, then the speech.
    call.server_event(Some(server("output_audio_buffer.started")), last + 2 * AUDIO_GAP);
    assert!(call.control(done(), last + 2 * AUDIO_GAP).is_empty());
    let speech = Some(server("input_audio_buffer.speech_started"));
    assert_eq!(
        names(call.server_event(speech, last + 3 * AUDIO_GAP)),
        ["reply_done", "speech_started"]
    );
}

/// T1: the data channel paces the camera view (owner, 2026-12-08: a frame
/// every second). The end of the user's speech holds its frames only until
/// the first response for it is created, whose input is then fixed; a late
/// end of an earlier reply does not end the hold, and a response that calls
/// a tool does not hold frames again while the tool runs.
#[tokio::test(start_paused = true)]
async fn the_speech_end_holds_the_view_until_the_reply_to_it_starts() {
    use crate::bridge_vision::{Look, look, run, speech_scope};
    speech_scope(async {
        run(true);
        let (mut call, _server) = realtime();
        let now = Instant::now();
        let mut feed = |event: serde_json::Value| {
            call.server_event(Some(event.to_string()), now);
            look().unwrap()
        };
        let input = |kind: &str| serde_json::json!({"type": format!("input_audio_buffer.{kind}")});
        let response = |kind: &str, id: &str, output: &str| {
            serde_json::json!({"type": format!("response.{kind}"), "response": {"id": id, "output": [{"type": output}]}})
        };
        assert_eq!(feed(input("speech_started")), Look::Listening, "frames flow while the user speaks");
        assert_eq!(feed(input("speech_stopped")), Look::Answering);
        assert_eq!(feed(input("committed")), Look::Answering);
        assert_eq!(feed(response("done", "resp_0", "message")), Look::Answering, "an earlier reply");
        assert_eq!(feed(response("created", "resp_1", "function_call")), Look::Listening);
        assert_eq!(feed(response("done", "resp_1", "function_call")), Look::Listening, "a tool call");
        assert_eq!(feed(input("committed")), Look::Listening, "the tool's reply is due, not a new one");
        assert_eq!(feed(response("created", "resp_2", "message")), Look::Listening);
        assert_eq!(feed(response("done", "resp_2", "message")), Look::Listening);
        // The user speaks again and cuts in before the reply starts: the hold ends.
        assert_eq!(feed(input("speech_started")), Look::Listening);
        assert_eq!(feed(input("speech_stopped")), Look::Answering);
        assert_eq!(feed(input("speech_started")), Look::Listening);
    })
    .await;
}
