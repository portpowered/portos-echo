//! T3 (owner, 2026-12-04): the runner's work shows the pack's thinking face.
use super::*;
use crate::bridge_mcp::bridge_presentation::Presentation;
use echo_contracts::secret::Secret;
use echo_screen_contract::UiState;
use serde_json::Value;
use tokio::{sync::mpsc, time::Instant};

fn auto_rows(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "emotion.auto")
        .map(|row| json!({"name":row["name"],"on":row["on"],"run_id":row["run_id"]}))
        .collect()
}

fn work_starts(view: &mut View<'_>) {
    view.session(SessionNotice::Run(Notice::Thinking)).unwrap();
}

#[tokio::test(start_paused = true)]
async fn delegated_work_shows_thinking_until_the_reply_and_traces_on_and_off() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let mut trace = Trace::open(&path, "chatgpt").unwrap();
    let health = Health::offline();
    let (send, mut receive) = mpsc::channel(16);
    let mut screen = Screen::bind(None).await.unwrap();
    screen.presentation = Presentation::new(Some(send));
    let mut view = View::new(&screen, &health, &mut trace);
    view.observe(ServeNotice::Listening).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    work_starts(&mut view);
    work_starts(&mut view);
    assert_eq!(receive.try_recv().unwrap(), UiState::Thinking);
    assert!(receive.try_recv().is_err(), "one Thinking for one piece of work");
    view.session(SessionNotice::Run(Notice::ReplyStarted)).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Speaking);
    // Work that ends without a reply gives the face back at the run's end.
    work_starts(&mut view);
    assert_eq!(receive.try_recv().unwrap(), UiState::Thinking);
    view.session(SessionNotice::Completed(Stats::default())).unwrap();
    drop(view);
    assert_eq!(
        auto_rows(&path),
        [
            json!({"name":"thinking","on":true,"run_id":"run-1"}),
            json!({"name":"thinking","on":false,"run_id":"run-1"}),
            json!({"name":"thinking","on":true,"run_id":"run-1"}),
            json!({"name":"thinking","on":false,"run_id":"run-1"}),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn an_open_surface_keeps_the_screen_while_the_runner_works() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let mut trace = Trace::open(&path, "chatgpt").unwrap();
    let health = Health::offline();
    let (_states, input) = mpsc::channel(1);
    let server = echo_screen_server::serve(([127, 0, 0, 1], 0).into(), Secret::new("synthetic-pair".into()), input)
        .await
        .unwrap();
    let a2ui = crate::bridge_a2ui::A2ui::new(server.a2ui(), 300);
    a2ui.cover(true);
    let (send, mut receive) = mpsc::channel(16);
    let mut screen = Screen::bind(None).await.unwrap();
    screen.presentation = Presentation::new(Some(send));
    screen.set_a2ui(a2ui);
    let mut view = View::new(&screen, &health, &mut trace);
    view.observe(ServeNotice::Listening).unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Listening);
    work_starts(&mut view);
    assert!(receive.try_recv().is_err(), "a video or map stays up");
    drop(view);
    assert_eq!(auto_rows(&path), Vec::<Value>::new());
}

#[tokio::test(start_paused = true)]
async fn a_show_emotion_face_wins_over_thinking_which_resumes_after_it() {
    let (send, mut receive) = mpsc::channel(8);
    let screen = Presentation::new(Some(send));
    screen.publish(UiState::Listening).unwrap();
    screen.thinking().unwrap();
    assert_eq!(receive.recv().await.unwrap(), UiState::Listening);
    assert_eq!(receive.recv().await.unwrap(), UiState::Thinking);
    let face = crate::bridge_runtime::bridge_screen::emotion::face("wink").unwrap();
    let deadline = Instant::now() + std::time::Duration::from_millis(2_400);
    assert!(screen.show_emotion(face.clone(), deadline).unwrap());
    assert_eq!(receive.recv().await.unwrap(), face);
    // More work while the face shows does not cut it short.
    screen.thinking().unwrap();
    assert!(receive.try_recv().is_err());
    tokio::time::advance(std::time::Duration::from_millis(2_400)).await;
    screen.advance_emotion().await.unwrap();
    assert_eq!(receive.recv().await.unwrap(), UiState::Thinking);
}

fn drain(receive: &mut mpsc::Receiver<UiState>) -> Vec<UiState> {
    std::iter::from_fn(|| receive.try_recv().ok()).collect()
}

fn shown_rows(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "emotion.shown")
        .map(|row| json!({"name":row["name"],"duration_ms":row["duration_ms"],"requested_ms":row["requested_ms"]}))
        .collect()
}

/// The device's turn (2026-12-05, dots 1.6.0), in its order and at its
/// times: delegated work, a first reply, more work, `show_emotion` angry for
/// 8 s asked through the runner's tool, then the work ends, the reply speaks,
/// pauses, completes and the turn ends, all before the face's deadline. Only
/// angry reaches the screen until 8000 ms; then the screen shows the turn's
/// end, never sooner.
#[tokio::test(start_paused = true)]
async fn a_face_asked_for_mid_reply_holds_through_thinking_and_speaking_until_its_deadline() {
    use crate::bridge_voice::voice_tools::emotion::{Art, Faces};
    use UiState::{Listening, Speaking, Thinking};
    use std::time::Duration;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("trace");
    let mut trace = Trace::open(&path, "chatgpt").unwrap();
    let health = Health::offline();
    let (send, mut receive) = mpsc::channel(16);
    let mut screen = Screen::bind(None).await.unwrap();
    screen.presentation = Presentation::new(Some(send));
    let faces = Faces::new(screen.presentation.clone(), trace.clone(), Art::Drawn(&["angry"]));
    let mut view = View::new(&screen, &health, &mut trace);
    view.observe(ServeNotice::Listening).unwrap();
    // 537036 delegation.created and thinking on, 537738 a reply, 538317 work.
    for (after, notice) in [
        (0, Notice::Thinking),
        (701, Notice::ReplyStarted),
        (579, Notice::Thinking),
    ] {
        tokio::time::advance(Duration::from_millis(after)).await;
        view.session(SessionNotice::Run(notice)).unwrap();
    }
    tokio::time::advance(Duration::from_millis(2_403)).await;
    // 540720 item/tool/call show_emotion, 540723 emotion.shown angry.
    assert!(!faces.call(&json!({"name":"angry","duration_ms":8000})).await.is_error);
    let face = crate::bridge_runtime::bridge_screen::emotion::face("angry").unwrap();
    assert_eq!(drain(&mut receive), [Listening, Thinking, Speaking, Thinking, face]);
    // 2 s in (delegation.resolved 542359); 543518 thinking off as the reply
    // speaks; 545666 reply.played as it pauses, completes and the turn ends;
    // 6 s in; 1 ms before the deadline.
    for (after, notice) in [
        (2_000, None),
        (795, Some(SessionNotice::Run(Notice::ReplyStarted))),
        (2_148, Some(SessionNotice::Run(Notice::ReplyPaused))),
        (0, Some(SessionNotice::ReplyCompleted(Stats::default()))),
        (0, Some(SessionNotice::Completed(Stats::default()))),
        (1_057, None),
        (1_999, None),
    ] {
        tokio::time::advance(Duration::from_millis(after)).await;
        if let Some(notice) = notice {
            view.session(notice).unwrap();
        }
        screen.presentation.expire_emotion().unwrap();
        assert!(drain(&mut receive).is_empty(), "angry holds");
    }
    tokio::time::advance(Duration::from_millis(1)).await;
    screen.presentation.advance_emotion().await.unwrap();
    let ready = UiState::Ready {
        message: "Echo Live ready".into(),
    };
    assert_eq!(drain(&mut receive), [ready]);
    drop(view);
    assert_eq!(
        shown_rows(&path),
        [json!({"name":"angry","duration_ms":8000,"requested_ms":8000})]
    );
}
