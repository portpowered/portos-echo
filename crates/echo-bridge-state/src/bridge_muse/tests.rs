//! T3: the bridge's Muse backend over the shipped link and the loopback fake.
use super::*;
use echo_contracts::ids::DelegationId;
use echo_svc_muse::{
    fake::{FakeMuse, PROGRESS},
    import_pairing,
};

const SETTLE: Duration = Duration::from_secs(10);

fn task(deadline_seconds: u64) -> Task {
    Task {
        delegation_id: DelegationId::new("synthetic-delegation").unwrap(),
        instructions: "Run the test job".into(),
        context: serde_json::Value::Null,
        deadline_seconds,
        max_tool_calls: 8,
    }
}

async fn paired(fake: &FakeMuse, directory: &Path) -> Muse {
    crate::bridge_private::directory(directory).unwrap();
    import_pairing(&directory.join(PAIRING), &fake.upstream_pairing()).unwrap();
    let muse = Muse::start(directory, Some(fake.roots_pem()), None);
    assert_eq!(muse.settled(SETTLE).await, (ServiceState::Registered, None));
    assert!(muse.paired());
    muse
}

#[tokio::test]
async fn t3_muse_backend_reports_progress_and_the_gadget_result() {
    let fake = FakeMuse::start().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let muse = paired(&fake, &root.path().join("muse")).await;
    let id = muse.submit(task(60)).await.unwrap();
    let prompt = fake.prompt(0).await.unwrap();
    assert_eq!(prompt.task_id, Some(id.to_string()));
    assert_eq!(
        muse.next_event(&id).await,
        Some(TaskEvent::Progress {
            task_id: id.clone(),
            message: PROGRESS.into()
        })
    );
    fake.report(&id.to_string(), "completed", "Muse test job completed")
        .await
        .unwrap();
    assert_eq!(
        muse.next_event(&id).await,
        Some(TaskEvent::Completed {
            task_id: id.clone(),
            summary: "Muse test job completed".into()
        })
    );
    assert_eq!(muse.next_event(&id).await, None);
    muse.stop().await.unwrap();
    assert!(root.path().join("muse").join(PAIRING).exists());
}

#[tokio::test]
async fn t3_muse_backend_expires_a_silent_task_and_cancels_unknown_ones() {
    let fake = FakeMuse::start().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let muse = paired(&fake, &root.path().join("muse")).await;
    let id = muse.submit(task(1)).await.unwrap();
    let terminal = loop {
        match muse.next_event(&id).await {
            Some(TaskEvent::Progress { .. }) => {}
            other => break other,
        }
    };
    assert_eq!(
        terminal,
        Some(TaskEvent::Failed {
            task_id: id.clone(),
            retryable: false,
            message: "Muse did not report a result in time".into()
        })
    );
    let unknown = TaskId::new("task-00000000-0000-4000-8000-000000000000").unwrap();
    assert_eq!(muse.cancel(&unknown).await, Err(AgentError::UnknownTask));
    assert_eq!(muse.next_event(&unknown).await, None);
    muse.stop().await.unwrap();
}

#[tokio::test]
async fn t3_muse_backend_unpair_removes_the_pairing_and_refuses_work() {
    let fake = FakeMuse::start().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let muse = paired(&fake, &root.path().join("muse")).await;
    muse.unpair();
    assert!(!muse.paired());
    assert_eq!(muse.submit(task(60)).await, Err(AgentError::UnscriptedTask));
    muse.stop().await.unwrap();
    assert_eq!(muse.status().0, ServiceState::PairingRemoved);
    assert!(!root.path().join("muse").join(PAIRING).exists());
}

#[tokio::test]
async fn t3_muse_backend_stays_off_without_a_pairing_or_roots() {
    let fake = FakeMuse::start().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let unpaired = Muse::start(&root.path().join("muse"), Some(fake.roots_pem()), None);
    assert_eq!(
        unpaired.status(),
        (ServiceState::Stopped, Some(ServiceError::PairingUnavailable))
    );
    assert!(!unpaired.paired());
    assert_eq!(unpaired.submit(task(60)).await, Err(AgentError::UnscriptedTask));
    unpaired.stop().await.unwrap();
    import_pairing(&root.path().join("muse").join(PAIRING), &fake.upstream_pairing()).unwrap();
    let untrusted = Muse::start(&root.path().join("muse"), None, None);
    assert_eq!(
        untrusted.status(),
        (ServiceState::Stopped, Some(ServiceError::TrustUnavailable))
    );
    assert_eq!(fake.observed().registrations, Vec::<serde_json::Value>::new());
}

#[tokio::test]
async fn t3_muse_backend_traces_link_states_without_secrets() {
    let fake = FakeMuse::start().await.unwrap();
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("muse");
    crate::bridge_private::directory(&directory).unwrap();
    import_pairing(&directory.join(PAIRING), &fake.upstream_pairing()).unwrap();
    let path = root.path().join("trace");
    let trace = Trace::open(&path, "chatgpt").unwrap();
    let muse = Muse::start(&directory, Some(fake.roots_pem()), Some(trace.clone()));
    assert_eq!(muse.settled(SETTLE).await.0, ServiceState::Registered);
    muse.unpair();
    muse.stop().await.unwrap();
    trace.finish().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let rows: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &serde_json::Value| row["event"] == "muse.link")
        .collect();
    assert_eq!(rows[0]["state"], "registered");
    assert!(rows.iter().any(|row| row["state"] == "pairingremoved"));
    let upstream: serde_json::Value = serde_json::from_slice(&fake.upstream_pairing()).unwrap();
    for field in ["access_token", "refresh_token"] {
        assert!(!text.contains(upstream[field].as_str().unwrap()));
    }
}
