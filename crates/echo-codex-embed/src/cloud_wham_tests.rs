//! Component T3 (the design's T2): [`Wham`] against a loopback fake of the
//! `/backend-api/wham` routes, with a fake `ChatGPT` sign-in in a temp Codex
//! home. Only 127.0.0.1; nothing refreshes, because the fake access token expires in 2100.
use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::mpsc,
};

const ACCOUNT: &str = "account-a";
const LONG: usize = 2_500;

/// One request to the fake backend, as it arrived.
struct Seen {
    target: String,
    head: String,
    body: String,
}

/// The fake's answer for one request line.
fn answer(method: &str, target: &str) -> (&'static str, String) {
    let path = target.split('?').next().unwrap_or_default();
    match (method, path) {
        ("GET", "/backend-api/wham/environments") => (
            "200 OK",
            r#"[{"id":"env-1","label":"portos-echo","is_pinned":true},{"id":"env-2","label":null}]"#.to_owned(),
        ),
        ("POST", "/backend-api/wham/tasks") => ("200 OK", r#"{"task":{"id":"task_e_1"}}"#.to_owned()),
        ("GET", "/backend-api/wham/tasks/list") if target.contains("environment_id=env-locked") => {
            ("401 Unauthorized", r#"{"detail":"token rejected"}"#.to_owned())
        }
        ("GET", "/backend-api/wham/tasks/list") => ("200 OK", list().to_string()),
        ("GET", "/backend-api/wham/tasks/task_e_1") => ("200 OK", details().to_string()),
        _ => ("404 Not Found", r#"{"detail":"missing"}"#.to_owned()),
    }
}

fn list() -> Value {
    json!({"items": [{
        "id": "task_e_1", "title": "Lint check", "updated_at": 1_764_000_000.5,
        "archived": false, "has_unread_turn": false,
        "task_status_display": {
            "environment_label": "portos-echo",
            "latest_turn_status_display": {
                "turn_status": "completed",
                "diff_stats": {"files_modified": 2, "lines_added": 10, "lines_removed": 3}
            }
        }
    }]})
}

fn details() -> Value {
    let message = |text: String| json!({"type": "message", "content": [{"content_type": "text", "text": text}]});
    json!({
        "task": {"id": "task_e_1", "title": "Lint check", "updated_at": 1_764_000_000.0},
        "task_status_display": {"latest_turn_status_display": {"turn_status": "failed"}},
        "current_assistant_turn": {
            "turn_status": "failed",
            "output_items": [
                message("one".to_owned()), message("two".to_owned()),
                message("three".to_owned()), message("x".repeat(LONG)),
            ]
        }
    })
}

/// The fake backend; its base URL and what it saw.
async fn wham() -> (String, mpsc::UnboundedReceiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/backend-api", listener.local_addr().unwrap()); // lint-rules: allow-literal the bound loopback address
    let (seen, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut bytes = Vec::new();
            let mut buffer = [0; 4096];
            let (head, length) = loop {
                let read = stream.read(&mut buffer).await.unwrap();
                bytes.extend_from_slice(&buffer[..read]);
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(str::to_owned)
                        })
                        .map_or(0, |value| value.trim().parse::<usize>().unwrap());
                    if bytes.len() >= end + 4 + length {
                        break (text[..end].to_owned(), length);
                    }
                }
            };
            let body = String::from_utf8_lossy(&bytes[bytes.len() - length..]).into_owned();
            let mut line = head.lines().next().unwrap_or_default().split(' ');
            let (method, target) = (line.next().unwrap_or_default(), line.next().unwrap_or_default());
            let (status, reply) = answer(method, target);
            let _ = seen.send(Seen {
                target: target.to_owned(),
                head: head.to_ascii_lowercase(),
                body,
            });
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (base, requests)
}

/// An unsigned JWT with `claims`.
fn jwt(claims: &Value) -> String {
    format!(
        "{}.{}.{}",
        base64url(br#"{"alg":"none","typ":"JWT"}"#),
        base64url(claims.to_string().as_bytes()),
        base64url(b"sig")
    )
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (index, byte)| {
            word | (u32::from(*byte) << (16 - 8 * index))
        });
        for index in 0..=chunk.len() {
            out.push(char::from(ALPHABET[((word >> (18 - 6 * index)) & 63) as usize]));
        }
    }
    out
}

/// A Codex home signed in to `ChatGPT` as [`ACCOUNT`], and its access token,
/// which expires in 2100.
fn home() -> (tempfile::TempDir, String) {
    let home = tempfile::tempdir().unwrap();
    let auth = json!({"chatgpt_account_id": ACCOUNT, "chatgpt_user_id": "user-a", "chatgpt_plan_type": "plus"});
    let claims = json!({"exp": 4_102_444_800_u64, "email": "user@example.com", "https://api.openai.com/auth": auth}); // lint-rules: allow-literal a JWT claim name, never fetched
    let access = jwt(&claims);
    let file = json!({
        "OPENAI_API_KEY": null,
        "tokens": {"id_token": jwt(&claims), "access_token": access, "refresh_token": "fake-refresh", "account_id": ACCOUNT},
    });
    std::fs::write(home.path().join("auth.json"), file.to_string()).unwrap();
    (home, access)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wham_starts_lists_and_reads_with_the_signed_in_account() {
    let (base, mut seen) = wham().await;
    let (home, access) = home();
    let cloud = Wham::new(home.path()).with_base_url(&base);

    let environments = cloud.environments().await.unwrap();
    let created = cloud
        .start("env-1", "run make lint-shape; change nothing", "main")
        .await
        .unwrap();
    let rows = cloud.tasks(Some("env-1"), 5).await.unwrap();
    let detail = cloud.task("task_e_1").await.unwrap();

    let root = base.trim_end_matches("/backend-api");
    assert_eq!(
        environments,
        [
            CloudEnvironment {
                id: "env-1".into(),
                label: Some("portos-echo".into()),
                pinned: true
            },
            CloudEnvironment {
                id: "env-2".into(),
                label: None,
                pinned: false
            },
        ]
    );
    assert_eq!(
        created,
        CreatedCloudTask {
            id: "task_e_1".into(),
            url: format!("{root}/codex/tasks/task_e_1")
        }
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].status, rows[0].environment_label.as_deref()),
        ("ready", Some("portos-echo"))
    );
    assert_eq!(rows[0].updated_at.as_deref(), Some("2025-11-24T16:00:00+00:00")); // lint-rules: allow-literal an RFC 3339 time, not an address
    assert_eq!(
        rows[0].diff,
        DiffCounts {
            files_changed: 2,
            lines_added: 10,
            lines_removed: 3
        }
    );
    assert_eq!(
        (detail.status, detail.attempt_status, detail.title.as_str()),
        ("error", "failed", "Lint check")
    );
    assert_eq!(&detail.messages[..2], ["two", "three"]);
    assert_eq!(detail.messages[2], "x".repeat(MESSAGE_CHARS));
    let shown = format!("{environments:?}{created:?}{rows:?}{detail:?}");
    assert!(
        !shown.contains(&access) && !shown.contains("fake-refresh"),
        "a result carries a credential"
    );

    let requests: Vec<Seen> = std::iter::from_fn(|| seen.try_recv().ok()).collect();
    let targets: Vec<&str> = requests
        .iter()
        .map(|seen| seen.target.split('?').next().unwrap_or_default())
        .collect();
    assert_eq!(
        targets[..3],
        [
            "/backend-api/wham/environments",
            "/backend-api/wham/tasks",
            "/backend-api/wham/tasks/list"
        ]
    );
    assert!(
        targets[3..]
            .iter()
            .all(|target| *target == "/backend-api/wham/tasks/task_e_1"),
        "{targets:?}"
    );
    for request in &requests {
        assert!(
            request
                .head
                .contains(&format!("authorization: bearer {}", access.to_ascii_lowercase())),
            "{}",
            request.target
        );
        assert!(
            request.head.contains(&format!("chatgpt-account-id: {ACCOUNT}")),
            "{}",
            request.target
        );
    }
    let body: Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!(
        body["new_task"],
        json!({"environment_id": "env-1", "branch": "main", "run_environment_in_qa_mode": false})
    );
    assert_eq!(
        body["input_items"][0]["content"][0]["text"],
        "run make lint-shape; change nothing"
    );
    assert_eq!(body["input_items"].as_array().map(Vec::len), Some(1));
    assert!(requests[2].target.contains("limit=5") && requests[2].target.contains("environment_id=env-1"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wham_reports_fixed_codes_without_backend_text() {
    let (base, _seen) = wham().await;
    let (home, _access) = home();
    let cloud = Wham::new(home.path()).with_base_url(&base);
    assert_eq!(cloud.task("task_e_gone").await, Err(CloudError::NotFound));
    assert_eq!(cloud.tasks(Some("env-locked"), 5).await, Err(CloudError::NotSignedIn));

    let signed_out = tempfile::tempdir().unwrap();
    let cloud = Wham::new(signed_out.path()).with_base_url(&base);
    assert_eq!(cloud.environments().await, Err(CloudError::NotSignedIn));
}
