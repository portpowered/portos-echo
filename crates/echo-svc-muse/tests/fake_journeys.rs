//! T3 journeys through the shipped link against the autonomous loopback fake,
//! starting from an imported SDK pairing as the operator would.
#![cfg(target_os = "linux")]

use std::{
    os::unix::fs::{DirBuilderExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

use echo_agent_api::Task;
use echo_contracts::{ids::DelegationId, task::TaskEvent};
use echo_svc_muse::{
    MuseLink, MuseService as _, ServiceError, ServiceState,
    fake::{FakeMuse, NODE_ID, PROGRESS},
    import_pairing,
};
use serde_json::{Value, json};

#[cfg(test)]
fn task() -> Task {
    Task {
        delegation_id: DelegationId::new("synthetic-delegation").unwrap(),
        instructions: "Run the test job".into(),
        context: json!({}),
        deadline_seconds: 60,
        max_tool_calls: 1,
    }
}

/// A private state directory: `tempdir()` follows the umask, which CI leaves at 0755.
#[cfg(test)]
fn private() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("muse");
    std::fs::DirBuilder::new().mode(0o700).create(&directory).unwrap();
    (root, directory)
}

#[cfg(test)]
async fn paired(fake: &FakeMuse, directory: &Path) -> MuseLink {
    let pairing = directory.join("pairing.json");
    import_pairing(&pairing, &fake.upstream_pairing()).unwrap();
    let link = MuseLink::start(&pairing, &directory.join("tasks.json"), fake.roots_pem()).unwrap();
    assert_eq!(link.wait_registered().await, Ok(()));
    link
}

#[tokio::test]
async fn t3_imported_pairing_reports_through_the_fake() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let link = paired(&fake, &directory).await;
    let registered = fake.observed().registrations;
    assert_eq!(registered.len(), 1);
    assert_eq!(registered[0]["params"]["node_id"], NODE_ID);
    let commands = registered[0]["params"]["commands_v2"].as_object().unwrap();
    assert_eq!(commands.keys().collect::<Vec<_>>(), ["echo.report.result"]);

    let id = link.submit(task()).await.unwrap();
    let prompt = fake.prompt(0).await.unwrap();
    assert_eq!(prompt.task_id.as_deref(), Some(id.to_string().as_str()));
    assert!(prompt.message.contains("Run the test job"));
    assert_eq!(
        link.next_event(&id).await,
        Ok(Some(TaskEvent::Progress {
            task_id: id.clone(),
            message: PROGRESS.into()
        }))
    );
    let result = fake
        .report(&id.to_string(), "completed", "Test job done")
        .await
        .unwrap();
    assert_eq!(result["ok"], true);
    assert_eq!(result["payload"]["accepted"], true);
    assert_eq!(
        link.next_event(&id).await,
        Ok(Some(TaskEvent::Completed {
            task_id: id.clone(),
            summary: "Test job done".into()
        }))
    );
    assert_eq!(link.next_event(&id).await, Ok(None));
    assert_eq!(link.stop().await, Ok(()));
    assert!(directory.join("pairing.json").exists());
}

#[tokio::test]
async fn t3_operator_unpair_removes_the_pairing() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let link = paired(&fake, &directory).await;
    let mut status = link.subscribe();
    assert_eq!(status.borrow_and_update().0, ServiceState::Registered);
    assert_eq!(link.unpair().await, Ok(()));
    assert_eq!(link.state(), ServiceState::PairingRemoved);
    assert!(!directory.join("pairing.json").exists());
    assert_eq!(link.submit(task()).await, Err(ServiceError::NotReady));
}

#[tokio::test]
async fn t3_peer_unpair_removes_the_pairing() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let link = paired(&fake, &directory).await;
    let mut status = link.subscribe();
    fake.unpair().await.unwrap();
    let (state, _) = *status
        .wait_for(|(state, _)| *state == ServiceState::PairingRemoved)
        .await
        .unwrap();
    assert_eq!(state, ServiceState::PairingRemoved);
    assert!(!directory.join("pairing.json").exists());
    assert_eq!(link.stop().await, Ok(()));
}

#[tokio::test]
async fn t3_import_keeps_only_the_link_fields() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let pairing = directory.join("pairing.json");
    import_pairing(&pairing, &fake.upstream_pairing()).unwrap();
    let mode = std::fs::metadata(&pairing).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let record: Value = serde_json::from_slice(&std::fs::read(&pairing).unwrap()).unwrap();
    let mut keys = record.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        [
            "access_token",
            "access_token_saved_at",
            "api_url_v2",
            "node_id",
            "noise_host",
            "noise_static_key",
            "refresh_token",
            "version"
        ]
    );
    let first = record["noise_static_key"].clone();
    import_pairing(&pairing, &fake.upstream_pairing()).unwrap();
    let again: Value = serde_json::from_slice(&std::fs::read(&pairing).unwrap()).unwrap();
    assert_ne!(again["noise_static_key"], first);
}

#[tokio::test]
async fn t3_import_refuses_unsafe_input_without_writing() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let pairing = directory.join("pairing.json");
    let upstream: Value = serde_json::from_slice(&fake.upstream_pairing()).unwrap();
    let mut cases = vec![b"not json".to_vec(), vec![b' '; 70_000]];
    for (field, value) in [
        ("node_id", json!("Gadget-FA4E00")),
        ("node_id", json!("gadget-fa4e0")),
        ("access_token", json!("")),
        ("refresh_token", json!("bad token")),
        ("access_token_saved_at", json!(-1.0)),
        ("noise_host", json!("127.0.0.1/path")),
        ("api_url_v2", json!("http://127.0.0.1:1")),
    ] {
        let mut input = upstream.clone();
        input[field] = value;
        cases.push(input.to_string().into_bytes());
    }
    for input in cases {
        assert_eq!(import_pairing(&pairing, &input), Err(ServiceError::UnsafePairing));
        assert!(!pairing.exists());
    }
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        import_pairing(&pairing, &fake.upstream_pairing()),
        Err(ServiceError::UnsafePairing)
    );
    assert!(!pairing.exists());
}

#[tokio::test]
async fn t3_import_refuses_a_pairing_a_link_holds() {
    let fake = FakeMuse::start().await.unwrap();
    let (_root, directory) = private();
    let link = paired(&fake, &directory).await;
    let pairing = directory.join("pairing.json");
    let before = std::fs::read(&pairing).unwrap();
    assert_eq!(
        import_pairing(&pairing, &fake.upstream_pairing()),
        Err(ServiceError::UnsafePairing)
    );
    assert_eq!(std::fs::read(&pairing).unwrap(), before);
    assert_eq!(link.stop().await, Ok(()));
}
