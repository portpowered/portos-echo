use super::{Account, Error, Presentation, Trace, UiAction, UiState};
use crate::bridge_mcp::{Grant, bridge_operations::Operation};
use echo_screen_contract::Step;
use std::{
    hash::{BuildHasher, RandomState},
    sync::Arc,
};

pub(super) fn handle(
    action: &UiAction,
    presentation: &Presentation,
    account: Option<&Account>,
    grant: impl Fn() -> Option<Arc<Grant>>,
    trace: &mut Trace,
) -> Option<Result<(), Error>> {
    if !matches!(
        action,
        UiAction::SetupWifi | UiAction::SetupChatgpt | UiAction::SetupPortos | UiAction::CancelPortosLink { .. }
    ) {
        return None;
    }
    Some(presentation.visible().and_then(|state| {
        let reason = match (action, state) {
            (
                UiAction::CancelPortosLink { attempt_id },
                UiState::LinkCode {
                    attempt_id: Some(shown),
                    ..
                },
            ) if *attempt_id == shown && grant().is_some_and(|owner| owner.cancel_setup_link(&shown)) => "cancelled",
            (UiAction::CancelPortosLink { .. }, _) => "stale_attempt",
            (UiAction::SetupWifi, UiState::Setup { wifi: Step::Todo, .. }) => "wifi_opened",
            (_, UiState::Setup { wifi: Step::Todo, .. }) => "wifi_required",
            (
                UiAction::SetupChatgpt,
                UiState::Setup {
                    chatgpt: Step::Todo, ..
                },
            ) if account.is_some_and(Account::relink_start) => "signin_started",
            (UiAction::SetupPortos, UiState::Setup { portos: Step::Todo, .. }) => {
                let id = format!("link-{:016x}", RandomState::new().hash_one(0_u8));
                if grant().is_some_and(|owner| owner.start_link_operation(Operation::Link, Some(id)).is_ok()) {
                    "link_started"
                } else {
                    "unavailable"
                }
            }
            _ => "unavailable",
        };
        trace.record("screen.setup_action", None, serde_json::json!({"reason":reason}))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn wifi_gates_actions_and_unsupported_wifi_allows_signin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace");
        let mut trace = Trace::open(&path, "chatgpt").unwrap();
        let screen = Presentation::new(None);
        let account = Account::new(echo_config::LiveMode::Chatgpt, screen.clone(), trace.clone());
        account.relink(true).unwrap();
        let setup = |wifi| UiState::Setup {
            muted: false,
            wifi,
            chatgpt: Step::Todo,
            portos: Step::Todo,
        };
        screen.setup(Some(setup(Step::Todo))).unwrap();
        for action in [UiAction::SetupWifi, UiAction::SetupChatgpt, UiAction::SetupPortos] {
            handle(&action, &screen, Some(&account), || None, &mut trace)
                .unwrap()
                .unwrap();
            assert_eq!(screen.visible().unwrap(), setup(Step::Todo));
        }
        screen.setup(Some(setup(Step::Unavailable))).unwrap();
        handle(&UiAction::SetupChatgpt, &screen, Some(&account), || None, &mut trace)
            .unwrap()
            .unwrap();
        assert!(matches!(
            screen.visible().unwrap(),
            UiState::OpenAiRelink { starting: true, .. }
        ));
        let rows = std::fs::read_to_string(path).unwrap();
        let reasons: Vec<_> = rows
            .lines()
            .map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap())
            .filter(|row| row["event"] == "screen.setup_action")
            .map(|row| row["reason"].clone())
            .collect();
        assert_eq!(
            serde_json::json!(reasons),
            serde_json::json!(["wifi_opened", "wifi_required", "wifi_required", "signin_started"])
        );
    }
}
