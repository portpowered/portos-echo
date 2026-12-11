use super::*;
use crate::{bridge_endpoint::voice::Voice, bridge_voice::ServeNotice};
use echo_contracts::endpoint::{AssistantState, Reply, StartSessionReply};

// T3: the screen action reaches the real admission inbox with a fake call owner.
#[tokio::test(start_paused = true)]
async fn idle_screen_action_starts_one_conversation_with_the_same_text() {
    let world = world(300).await;
    world.render(gallery("recipe")).await;
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    world.a2ui.attach_voice(voice.clone());
    world
        .a2ui
        .received(action("next_step", "recipe", &json!({"from":1})))
        .await;
    let start = voice.next_start().await;
    assert_eq!(
        start.payload.initial_text.as_deref(),
        Some(r#"Screen action next_step on surface recipe. Context: {"from":1}. Screen data: {"title":"Red pandas"}"#),
    );
    assert!(!start.payload.listen);
    start.refuse(Reply::StartSession(StartSessionReply::admitted(
        "fixture-session",
        AssistantState::Thinking,
    )));
    world.a2ui.finish_start().await;
    let routes: Vec<_> = world
        .rows("a2ui.action")
        .into_iter()
        .map(|row| json!([row["name"], row["surface_id"], row["routed"]]))
        .collect();
    assert_eq!(routes, [json!(["next_step", "recipe", "new_delegation"])]);
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
}
