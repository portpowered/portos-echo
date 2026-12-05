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

/// The device's turn (2026-12-04, dots 1.6.0): delegated work, a reply,
/// `show_emotion` angry for 8 s mid-reply, then the reply's gaps toggle the
/// thinking face. Only angry reaches the screen until its deadline.
#[tokio::test(start_paused = true)]
async fn a_face_asked_for_mid_reply_holds_through_thinking_and_speaking_until_its_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let mut trace = Trace::open(&directory.path().join("trace"), "chatgpt").unwrap();
    let health = Health::offline();
    let (send, mut receive) = mpsc::channel(16);
    let mut screen = Screen::bind(None).await.unwrap();
    screen.presentation = Presentation::new(Some(send));
    let mut view = View::new(&screen, &health, &mut trace);
    view.observe(ServeNotice::Listening).unwrap();
    work_starts(&mut view);
    view.session(SessionNotice::Run(Notice::ReplyStarted)).unwrap();
    let face = crate::bridge_runtime::bridge_screen::emotion::face("angry").unwrap();
    let deadline = Instant::now() + std::time::Duration::from_millis(8_000);
    assert!(screen.presentation.show_emotion(face.clone(), deadline).unwrap());
    work_starts(&mut view);
    view.session(SessionNotice::Run(Notice::ReplyStarted)).unwrap();
    work_starts(&mut view);
    let mut shown = Vec::new();
    while let Ok(state) = receive.try_recv() {
        shown.push(state);
    }
    assert_eq!(
        shown,
        [UiState::Listening, UiState::Thinking, UiState::Speaking, face.clone()]
    );
    tokio::time::advance(std::time::Duration::from_millis(7_999)).await;
    screen.presentation.expire_emotion().unwrap();
    assert!(receive.try_recv().is_err(), "angry holds until its deadline");
    tokio::time::advance(std::time::Duration::from_millis(1)).await;
    screen.presentation.advance_emotion().await.unwrap();
    assert_eq!(receive.try_recv().unwrap(), UiState::Thinking);
}
