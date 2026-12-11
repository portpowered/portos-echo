use super::{inbox::WakeRefused, *};
use crate::{bridge_endpoint::voice::Voice, bridge_voice::ServeNotice};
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
        mode,
    }
}

#[test]
fn wake_text_formats_params() {
    let mut wake = wake(WakeMode::InjectOrStart);
    assert_eq!(wake_text(&wake), TEXT);
    wake.params = None;
    assert_eq!(wake_text(&wake), "Wake marker");
}

#[tokio::test(start_paused = true)]
async fn live_wake_is_injected_once() {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    voice.observe(&ServeNotice::Listening).unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice, receiver, None);
    assert_eq!(inbox.post(wake(WakeMode::InjectOnly)).await.is_ok(), true);
}

#[tokio::test(start_paused = true)]
async fn idle_wake_starts_a_session_with_params_block() {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, None);
    let admit = async {
        let start = voice.next_start().await;
        assert_eq!(start.payload.initial_text.as_deref(), Some(TEXT));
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
