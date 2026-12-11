//! T1: generated-image completion on the call's own notification stream.
use super::*;
use std::{
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

fn config(root: &Path) -> echo_config::BridgeConfig {
    let mut config =
        echo_config::BridgeConfig::from_toml_str(include_str!("../../../../../examples/bridge.example.toml")).unwrap();
    config.codex.home = Some(root.join("codex"));
    config.home = Some(echo_config::HomeConfig {
        dir: root.into(),
        agent_tools: echo_config::AgentTools::default(),
    });
    config
}

#[tokio::test(start_paused = true)]
async fn completed_image_copied_to_media() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("codex/generated/x.png");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, PNG).unwrap();
    let destination = root.path().join("media/images/x.png");
    let note = format!(
        "Edited image saved: {}, show it with Image url /media/images/x.png",
        destination.display()
    );
    let item = json!({"type":"imageGeneration","id":"edit-test","status":"completed","savedPath":source});
    Box::pin(exchange(root.path(), [("thread-1", "turn-1", item)], Some(&note))).await;
    assert_eq!(std::fs::read(&destination).unwrap(), PNG);
    assert_eq!(
        std::fs::metadata(destination).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(receipts(root.path()), [json!(["image", null])]);
    writeln!(
        std::io::stdout(),
        "U11 copied: bytes=8 mode=0600 url=/media/images/x.png exact_developer_note=true"
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn saved_path_outside_codex_home_refused() {
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("outside.png");
    let codex = root.path().join("codex");
    std::fs::create_dir(&codex).unwrap();
    std::fs::write(&outside, PNG).unwrap();
    symlink(&outside, codex.join("linked.png")).unwrap();
    symlink(root.path(), codex.join("linked-dir")).unwrap();
    std::fs::hard_link(&outside, codex.join("hardlinked.png")).unwrap();
    let paths = [
        outside,
        codex.join("linked.png"),
        codex.join("linked-dir/outside.png"),
        codex.join("../outside.png"),
        codex.join("hardlinked.png"),
    ];
    Box::pin(exchange(
        root.path(),
        paths.map(|path| {
            (
                "thread-1",
                "turn-1",
                json!({
                    "type":"imageGeneration","id":"edit-test","status":"completed","savedPath":path
                }),
            )
        }),
        None,
    ))
    .await;
    assert!(!root.path().join("media/images").exists());
    assert_eq!(receipts(root.path()), vec![json!(["image", "refused"]); 5]);
    writeln!(
        std::io::stdout(),
        "U11 refused: outside=1 leaf_symlink=1 directory_symlink=1 parent_escape=1 hardlink=1 published=0 notes=0"
    )
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn unusable_image_completions_publish_nothing() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("codex/x.png");
    std::fs::create_dir(source.parent().unwrap()).unwrap();
    std::fs::write(&source, PNG).unwrap();
    let mut item = json!({"type":"imageGeneration","id":"edit-test","status":"completed","savedPath":source});
    let mut failed = item.clone();
    failed["status"] = json!("failed");
    let mut missing = item.clone();
    missing["savedPath"] = Value::Null;
    let mut absent = item.clone();
    absent["savedPath"] = json!(root.path().join("codex/absent.png"));
    let empty_path = root.path().join("codex/empty.png");
    std::fs::File::create(&empty_path).unwrap();
    let mut empty = item.clone();
    empty["savedPath"] = json!(empty_path);
    let images = root.path().join("media/images");
    std::fs::create_dir_all(&images).unwrap();
    let stale = item.clone();
    let foreign = item.clone();
    item["type"] = json!("webSearch");
    Box::pin(exchange(
        root.path(),
        [
            ("thread-1", "turn-1", failed),
            ("thread-1", "turn-1", missing),
            ("thread-1", "turn-1", absent),
            ("thread-1", "turn-1", empty),
            ("thread-1", "turn-previous", stale),
            ("foreign", "turn-1", foreign),
            ("thread-1", "turn-1", item),
        ],
        None,
    ))
    .await;
    assert_eq!(std::fs::read_dir(images).unwrap().count(), 0);
    assert_eq!(receipts(root.path()), vec![json!(["image", "refused"]); 2]);
    writeln!(
        std::io::stdout(),
        "U11 unusable: empty=refused; failed, missing, stale, foreign, non-image and ended turn publish=0 notes=0"
    )
    .unwrap();
}

async fn exchange<const N: usize>(root: &Path, items: [(&str, &str, Value); N], note: Option<&str>) {
    let (mut io, mut server) = fixture();
    let config = config(root);
    let client = async {
        let mut call = Call::new(&mut io);
        call.setup_trace = Some(crate::bridge_trace::Trace::open(&root.join("trace"), "chatgpt").unwrap());
        call.start(
            &Options {
                connections: Some(&config),
                ..options()
            },
            vec![],
            "fixture-offer",
            deadline(),
        )
        .await
        .unwrap();
        assert!(matches!(call.next().await.unwrap(), Event::TurnStarted { .. }));
        for _ in 0..N {
            assert!(matches!(call.next().await.unwrap(), Event::Other));
        }
        assert!(matches!(call.next().await.unwrap(), Event::TurnCompleted { .. }));
        assert!(matches!(call.next().await.unwrap(), Event::Other));
        call.stop(deadline()).await.unwrap();
    };
    std::fs::write(root.join("codex/late.png"), PNG).unwrap();
    tokio::time::timeout_at(deadline(), async {
        tokio::join!(client, remote(&mut server, root, items, note));
    })
    .await
    .unwrap();
}

async fn remote<'a>(
    server: &mut Server,
    root: &Path,
    items: impl IntoIterator<Item = (&'a str, &'a str, Value)>,
    note: Option<&str>,
) {
    for method in ["config/batchWrite", "config/mcpServer/reload", "app/installed"] {
        let request = read(server).await;
        assert_eq!(request["method"], method);
        write(server, json!({"id":request["id"],"result":{}})).await;
    }
    start(server).await;
    notification(
        server,
        "turn/started",
        json!({"threadId":"thread-1","turn":{"id":"turn-1"}}),
    )
    .await;
    for (thread, turn, item) in items {
        notification(
            server,
            "item/completed",
            json!({"threadId":thread,"turnId":turn,"item":item}),
        )
        .await;
    }
    if let Some(note) = note {
        expect_note(server, note).await;
    }
    notification(
        server,
        "turn/completed",
        json!({"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}),
    )
    .await;
    notification(
        server,
        "item/completed",
        json!({"threadId":"thread-1","turnId":"turn-1","item":{
            "type":"imageGeneration","status":"completed","savedPath":root.join("codex/late.png")
        }}),
    )
    .await;
    stop(server).await;
}

async fn expect_note(server: &mut Server, note: &str) {
    let request = read(server).await;
    assert_eq!(request["method"], "thread/inject_items");
    assert_eq!(
        request["params"],
        json!({"threadId":"thread-1","items":[{
            "type":"message","role":"developer","content":[{"type":"input_text","text":note}]
        }]})
    );
    write(server, json!({"id":request["id"],"result":{}})).await;
}

fn receipts(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("trace"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "media.saved")
        .map(|row| json!([row["kind"], row["outcome"]]))
        .collect()
}
