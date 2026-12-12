use super::*;
use crate::{bridge_voice::ServeNotice, bridge_wake::admission::Voice};
use echo_contracts::endpoint::{AssistantState, Reply, StartSessionReply};
use serde_json::json;
use tokio::{sync::watch, time::Duration};

const TEXT: &str =
    "Wake marker\n\nParameters (for you, never read aloud):\n```json\n{\n  \"kind\": \"synthetic alarm\"\n}\n```";

fn wake(mode: WakeMode) -> Wake {
    Wake {
        origin: WakeOrigin::Portos,
        text: "Wake marker".into(),
        params: json!({"kind":"synthetic alarm"}).as_object().cloned(),
        speak: true,
        mode,
        loop_id: None,
    }
}

#[test]
fn wake_text_formats_params() {
    let mut wake = wake(WakeMode::InjectOrStart);
    assert_eq!(wake_text(&wake), TEXT);
    wake.params = None;
    assert_eq!(wake_text(&wake), "Wake marker");
}

#[test]
fn trusted_watch_facts_share_the_private_params_block() {
    let mut wake = wake(WakeMode::InjectOrStart);
    wake.params = super::text::wake_params(wake.params, Some(json!({"timedOut":true})));
    let text = wake_text(&wake);
    let payload = text
        .strip_prefix("Wake marker\n\nParameters (for you, never read aloud):\n```json\n")
        .unwrap()
        .strip_suffix("\n```")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(payload).unwrap(),
        json!({"kind":"synthetic alarm","fired":{"timedOut":true}}),
    );
}

#[tokio::test(start_paused = true)]
async fn live_wake_is_injected_once() {
    let (voice, mut call, session) = live();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, None);
    let result = inbox.post(wake(WakeMode::InjectOnly)).await.unwrap();
    assert_eq!(result.via, Via::Inject);
    assert_eq!(result.session_id, session);
    assert_eq!(wake_text(&call.recv().await.wake), TEXT);
    assert!(call.take().is_none());
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
}

fn live() -> (Voice, CallInbox, String) {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let session = voice.begin_remote(AssistantState::Listening).unwrap();
    voice.remote_admitted(&session);
    let mut call = CallInbox::new(voice.live_wakes());
    call.bind(true);
    (voice, call, session)
}

#[tokio::test(start_paused = true)]
async fn quiet_screen_context_passes_a_wake_waiting_for_playback() {
    let (voice, call, _) = live();
    let live = voice.live_wakes();
    assert!(
        live.enqueue(PendingWake::new(wake(WakeMode::InjectOnly), None, None))
            .is_ok()
    );
    let screen = Wake {
        origin: WakeOrigin::Screen,
        text: "Screen action next_step on surface recipe.".into(),
        params: None,
        speak: false,
        ..wake(WakeMode::InjectOnly)
    };
    assert!(live.enqueue(PendingWake::new(screen, None, None)).is_ok());

    call.screen_ready().await;
    assert_eq!(
        call.take_screen().unwrap().wake.text,
        "Screen action next_step on surface recipe."
    );
    assert!(call.take_screen().is_none());
    call.ready().await;
    assert_eq!(wake_text(&call.take().unwrap().wake), TEXT);
    assert!(!call.pending());
}

#[tokio::test(start_paused = true)]
async fn ninth_wake_is_busy() {
    let (voice, call, _) = live();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice, receiver, None);
    for index in 1..=8 {
        assert_eq!(inbox.post(numbered(index, None)).await.unwrap().via, Via::Inject);
    }
    assert_eq!(inbox.post(numbered(9, None)).await, Err(WakeRefused::Busy));
    let texts: Vec<_> = std::iter::from_fn(|| call.take()).map(|wake| wake.wake.text).collect();
    assert_eq!(texts, ["1", "2", "3", "4", "5", "6", "7", "8"]);
}

#[tokio::test(start_paused = true)]
async fn loop_tick_replaces_older_tick() {
    let (voice, call, _) = live();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice, receiver, None);
    for index in 1..=8 {
        assert_eq!(
            inbox
                .post(numbered(index, (index == 3).then_some("loop")))
                .await
                .unwrap()
                .via,
            Via::Inject
        );
    }
    assert_eq!(inbox.post(numbered(9, Some("loop"))).await.unwrap().via, Via::Inject);
    let texts: Vec<_> = std::iter::from_fn(|| call.take()).map(|wake| wake.wake.text).collect();
    assert_eq!(texts, ["1", "2", "9", "4", "5", "6", "7", "8"]);
}

fn numbered(index: u8, loop_id: Option<&str>) -> Wake {
    Wake {
        origin: if loop_id.is_some() {
            WakeOrigin::Loop
        } else {
            WakeOrigin::Local
        },
        text: index.to_string(),
        loop_id: loop_id.map(|id| WakeId(id.into())),
        ..wake(WakeMode::InjectOnly)
    }
}

#[tokio::test(start_paused = true)]
async fn inject_only_dropped_at_session_end() {
    let (voice, mut call, _) = live();
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("trace.jsonl");
    let trace = crate::bridge_trace::Trace::open(&path, "api_key").unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, Some(&trace));
    assert_eq!(inbox.post(numbered(1, Some("loop"))).await.unwrap().via, Via::Inject);
    call.bind(false);
    voice.close_finished();
    let mut replacement = CallInbox::new(voice.live_wakes());
    replacement.bind(true);
    assert!(call.take().is_none());
    assert!(replacement.take().is_none());
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
    drop(inbox);
    drop(trace);
    let rows: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let seen: Vec<_> = rows
        .iter()
        .map(|row| json!([row["event"], row["origin"], row["reason"]]))
        .collect();
    assert_eq!(
        seen,
        [
            json!(["wake.received", "loop", null]),
            json!(["wake.dropped", "loop", "session_ended"])
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn idle_wake_starts_a_session_with_params_block() {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, None);
    let admit = async {
        let start = voice.next_start().await;
        let text = start.payload.initial_text.as_deref().unwrap();
        assert_eq!(
            super::park::opening_text(text, start.payload.context.as_ref(), false),
            TEXT
        );
        assert!(!start.payload.listen);
        start.refuse(Reply::StartSession(StartSessionReply::admitted(
            "synthetic-session",
            AssistantState::Thinking,
        )));
    };
    let (result, ()) = tokio::join!(inbox.post(wake(WakeMode::InjectOrStart)), admit);
    let result = result.unwrap();
    assert_eq!(result.session_id, "synthetic-session");
    assert_eq!(result.via, Via::Start);
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn inject_only_without_session_refused() {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, None);
    assert_eq!(
        inbox.post(wake(WakeMode::InjectOnly)).await,
        Err(WakeRefused::NoSession)
    );
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
}

#[tokio::test(start_paused = true)]
async fn idle_wake_requires_ready_voice() {
    let voice = Voice::default();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, None);
    assert_eq!(
        inbox.post(wake(WakeMode::InjectOrStart)).await,
        Err(WakeRefused::NotReady)
    );
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
}
