use super::*;
use echo_screen_contract::{Step, UiState};

#[tokio::test(start_paused = true)]
async fn t3_setup_link_cancel_expiry_and_denial_restore_checklist() {
    crate::bridge_mcp::bridge_component::drive(async {
        for outcome in ["cancel", "expired_token", "access_denied"] {
            let mock = echo_mcp_auth::mock::Mock::bind().await.unwrap();
            mock.state.lock().unwrap().polling.push_back(outcome.into());
            let dir = tempfile::tempdir().unwrap();
            let (mut runtime, mut states) = owner(&mock, dir.path()).await;
            let setup = UiState::Setup {
                muted: false,
                wifi: Step::Unavailable,
                chatgpt: Step::Done,
                portos: Step::Todo,
            };
            runtime.grant.presentation.setup(Some(setup.clone())).unwrap();
            assert_eq!(states.recv().await, Some(setup.clone()));
            assert!(
                runtime
                    .grant
                    .start_link_operation(Operation::Link, Some("active".into()))
                    .is_ok()
            );
            assert!(
                matches!(states.recv().await, Some(UiState::LinkCode {attempt_id: Some(id), ..}) if id == "active")
            );
            assert!(!runtime.grant.cancel_setup_link("stale"));
            if outcome == "cancel" {
                assert!(runtime.grant.cancel_setup_link("active"));
            } else {
                tokio::time::advance(Duration::from_secs(5)).await;
            }
            assert_eq!(states.recv().await, Some(setup));
            assert!(!runtime.grant.client.has_grant());
            runtime.close().await;
        }
    })
    .await;
}
