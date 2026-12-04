//! T3 lifecycle through the prebuilt production bridge, the in-process Muse fake and pinned host.
use super::super::super::process::owners::Completion;
#[cfg(unix)]
use super::super::super::process::owners::Host;
use super::*;

// M7's bridge and Muse link are Linux-only, so its T3 world tests and their helpers exist only on Unix.
#[cfg(unix)]
fn bridge() -> PathBuf {
    // Cargo places tests under <profile>/deps or <profile>/build/<crate>/<hash>/out.
    // Follow the executable so llvm-cov's separate target uses its own artifacts.
    let executable = std::env::current_exe().unwrap();
    let directory = executable
        .ancestors()
        .find(|path| matches!(path.file_name().and_then(|name| name.to_str()), Some("deps" | "build")))
        .and_then(Path::parent)
        .unwrap()
        .to_owned();
    let bridge = directory.join("echo-bridge");
    assert!(
        bridge.is_file(),
        "missing prebuilt echo-bridge in {}",
        directory.display()
    );
    bridge
}

#[cfg(unix)]
async fn start(world: &mut World, root: &Path, bridge: &Path, host: &Host) -> Result<(), String> {
    world.start(host.python(), bridge, root, false).await
}

async fn close(world: &mut World) -> Result<(), String> {
    let mut owned = std::mem::take(world);
    let mut completion = Completion::new("M7 Muse/bridge/relay/provider/spoof/host", async move {
        let result = owned.close().await;
        (owned, result)
    });
    completion.stop();
    let (owned, result) = completion.assert_closed().await;
    *world = owned;
    result
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "T3 requires Linux, pinned hassmic-host and the prebuilt bridge"]
async fn m7_partial_startup_reaps_host_and_all_listeners() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("world");
    let host_owner = Host::new();
    let mut world = World::default();
    assert_eq!(
        start(&mut world, &root, &root.join("missing-bridge"), &host_owner).await,
        Err("launch: cannot spawn owned process".into())
    );
    assert!(root.join("muse").join(super::super::muse::PAIRING).is_file());
    let host = world.host.as_mut().unwrap().observe_collection();
    assert_eq!(close(&mut world).await, Ok(()));
    assert!(host.try_recv().unwrap().success());
    assert!(!root.exists());
    host_owner.assert_closed();
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "T3 requires Linux, pinned hassmic-host and the prebuilt bridge"]
async fn m7_cancel_pending_task_joins_all_owners_and_removes_private_world() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("world");
    let cancel = parent.path().join("cancel");
    let host_owner = Host::new();
    let mut world = World::default();
    start(&mut world, &root, &bridge(), &host_owner).await.unwrap();
    let bridge = world.bridge.as_mut().unwrap().observe_collection();
    let host = world.host.as_mut().unwrap().observe_collection();
    // Cancel after a genuine submitted task has emitted Progress, before report.
    let mut task = None;
    let journey = world.speak_with(async |root, _muse, _interjection| {
        task = Some(progress(root).await?);
        std::fs::write(&cancel, "cancel").unwrap();
        std::future::pending::<Result<(), String>>().await
    });
    assert_eq!(
        super::super::super::controlled(
            journey,
            Some(&cancel),
            tokio::time::Instant::now() + std::time::Duration::from_secs(20)
        )
        .await,
        Err("sim: cancelled".into())
    );
    let mut failures = Vec::new();
    world.close_bridge(&mut failures).await;
    assert_eq!(failures, Vec::<String>::new());
    assert_cancelled_muse_task(&mut world, &task.unwrap());
    assert_eq!(
        world.control(json!({"action":"playback"})).await.unwrap()["pcm_bytes"],
        0
    );
    assert_eq!(close(&mut world).await, Ok(()));
    for collected in [bridge, host] {
        assert!(collected.try_recv().unwrap().success());
    }
    assert!(!root.exists());
    assert_eq!(
        world
            .trace
            .records
            .iter()
            .filter(|e| e["event"] == "muse.terminal")
            .count(),
        0
    );
    host_owner.assert_closed();
    assert_eq!(close(&mut world).await, Ok(()));
}

/// The stopped bridge left the abandoned task cancelled in its durable store.
/// The advisory prompt is best effort, so it is checked only when it arrived.
#[cfg(unix)]
fn assert_cancelled_muse_task(world: &mut World, id: &str) {
    let raw = std::fs::read(world.muse.root.join("tasks.json")).unwrap();
    let snapshot: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(snapshot["tasks"][0]["task_id"], id);
    assert_eq!(snapshot["tasks"][0]["state"], "cancelled");
    world.muse.collect().unwrap();
    let prompts = &world.muse.prompts;
    assert_eq!(prompts[0]["task_id"], id);
    if let Some(advisory) = prompts.get(1) {
        assert_eq!(prompts.len(), 2);
        assert_eq!(advisory["session_id"], prompts[0]["session_id"]);
        assert_eq!(
            advisory["message"],
            format!("Cancel task {id}. Do not call echo.report.result for it.")
        );
    }
}

#[tokio::test]
async fn m7_private_cleanup_failure_is_propagated() {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("world");
    std::fs::write(&root, "replacement").unwrap();
    let mut world = World {
        root: root.clone(),
        ..World::default()
    };
    assert!(
        world
            .close()
            .await
            .unwrap_err()
            .starts_with("m7: private world removal failed")
    );
    assert_eq!(std::fs::read(&root).unwrap(), b"replacement");
    std::fs::remove_file(root).unwrap();
    assert_eq!(close(&mut world).await, Ok(()));
}

#[tokio::test]
async fn m7_muse_owner_imports_a_private_pairing_and_trust_roots() {
    let parent = tempfile::tempdir().unwrap();
    let mut muse = super::super::muse::Muse::default();
    muse.start(parent.path()).await.unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&muse.root).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert!(muse.root.join(super::super::muse::PAIRING).is_file());
    assert!(
        std::fs::read_to_string(&muse.roots)
            .unwrap()
            .starts_with("-----BEGIN CERTIFICATE-----")
    );
    assert_eq!(
        muse.terminal("task-none", false).await,
        Err("m7: missing durable task".into())
    );
    muse.collect().unwrap();
    assert_eq!(muse.prompts, Vec::<Value>::new());
    muse.close();
    assert_eq!(muse.collect(), Err("m7: missing Muse fake".into()));
}
