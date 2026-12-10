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
const BRIEF: &str = "run make lint-shape; change nothing";
const LONG: usize = 2_500;

/// One request to the fake backend, as it arrived.
struct Seen {
    method: String,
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
        ("GET", "/backend-api/wham/tasks/task_e_2") => ("200 OK", diff_details().to_string()),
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

/// A task whose counts come from its unified diff and whose text is in its worklog.
fn diff_details() -> Value {
    let diff = "diff --git a/x b/x
--- a/x
+++ b/x
@@ -1 +1,2 @@
-old
+new
+more
";
    let worklog = |role: &str, part: Value| json!({"author": {"role": role}, "content": {"parts": [part]}});
    json!({
        "task": {"id": "task_e_2", "task_status_display": {"state": "applied"}},
        "current_diff_task_turn": {"output_items": [{"type": "pr", "output_diff": {"diff": diff}}]},
        "current_assistant_turn": {
            "turn_status": "cancelled",
            "worklog": {"messages": [
                worklog("Assistant", json!({"content_type": "TEXT", "text": "patched"})),
                worklog("assistant", json!("  ")),
                worklog("user", json!("not mine")),
            ]}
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
                method: method.to_owned(),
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
            out.push(char::from(
                ALPHABET[usize::try_from((word >> (18 - 6 * index)) & 63).unwrap()],
            ));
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
        // Upstream hands out the access token only with a refresh time; the 2100 expiry wins.
        "last_refresh": "2025-11-24T16:00:00Z", // lint-rules: allow-literal an RFC 3339 time, not an address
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
    let created = cloud.start("env-1", BRIEF, "main").await.unwrap();
    let rows = cloud.tasks(Some("env-1"), 5).await.unwrap();
    let detail = cloud.task("task_e_1").await.unwrap();

    let listed: Vec<_> = environments
        .iter()
        .map(|env| (env.id.as_str(), env.label.as_deref(), env.pinned))
        .collect();
    assert_eq!(listed, [("env-1", Some("portos-echo"), true), ("env-2", None, false)]);
    let url = format!("{}/codex/tasks/task_e_1", base.trim_end_matches("/backend-api"));
    assert_eq!((created.id.as_str(), created.url.as_str()), ("task_e_1", url.as_str()));
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (row.status, row.environment_label.as_deref()),
        ("ready", Some("portos-echo"))
    );
    assert_eq!(row.updated_at.as_deref(), Some("2025-11-24T16:00:00+00:00")); // lint-rules: allow-literal an RFC 3339 time, not an address
    let counts = (row.diff.files_changed, row.diff.lines_added, row.diff.lines_removed);
    assert_eq!(counts, (2, 10, 3));
    let read = (detail.status, detail.attempt_status, detail.title.as_str());
    assert_eq!(read, ("error", "failed", "Lint check"));
    assert_eq!(&detail.messages[..2], ["two", "three"]);
    assert_eq!(detail.messages[2], "x".repeat(MESSAGE_CHARS));
    let shown = format!("{environments:?}{created:?}{rows:?}{detail:?}");
    assert!(
        !shown.contains(&access) && !shown.contains("fake-refresh"),
        "a result carries a credential"
    );
    assert_requests(
        &std::iter::from_fn(|| seen.try_recv().ok()).collect::<Vec<_>>(),
        &access,
    );
}

/// Environments, create, list, then the read's GET, each with the account's
/// bearer token and account header; the create body and list query as upstream sent them.
fn assert_requests(requests: &[Seen], access: &str) {
    let targets: Vec<(&str, &str)> = requests
        .iter()
        .map(|seen| (seen.method.as_str(), seen.target.split('?').next().unwrap_or_default()))
        .collect();
    let paths =
        ["environments", "tasks", "tasks/list", "tasks/task_e_1"].map(|path| format!("/backend-api/wham/{path}"));
    let expected: Vec<(&str, &str)> = ["GET", "POST", "GET", "GET"]
        .into_iter()
        .zip(paths.iter().map(String::as_str))
        .collect();
    assert_eq!(targets, expected);
    let access = access.to_ascii_lowercase();
    for request in requests {
        let mut auth: Vec<String> = request
            .head
            .lines()
            .filter(|line| line.starts_with("authorization:") || line.starts_with("chatgpt-account-id:"))
            .map(|line| line.replace(&access, "<access>"))
            .collect();
        auth.sort();
        let expected = [
            "authorization: bearer <access>".to_owned(),
            format!("chatgpt-account-id: {ACCOUNT}"),
        ];
        assert_eq!(auth, expected, "{}", request.target);
    }
    let body: Value = serde_json::from_str(&requests[1].body).unwrap();
    let new_task = json!({"environment_id": "env-1", "branch": "main", "run_environment_in_qa_mode": false});
    assert_eq!(body["new_task"], new_task);
    assert_eq!(body["input_items"][0]["content"][0]["text"], BRIEF);
    assert_eq!(body["input_items"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        requests[2].target.split_once('?').map(|(_, query)| query),
        Some("limit=5&task_filter=current&environment_id=env-1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wham_reads_diff_counts_and_worklog_text_when_the_display_has_none() {
    let (base, _seen) = wham().await;
    let (home, _access) = home();
    let cloud = Wham::new(home.path()).with_base_url(&base);

    let detail = cloud.task("task_e_2").await.unwrap();

    let read = (detail.status, detail.attempt_status, detail.title.as_str());
    assert_eq!(read, ("applied", "pending", "<untitled>"));
    assert_eq!(detail.messages, ["patched"]);
    let counts = (
        detail.diff.files_changed,
        detail.diff.lines_added,
        detail.diff.lines_removed,
    );
    assert_eq!(counts, (1, 2, 1));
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
