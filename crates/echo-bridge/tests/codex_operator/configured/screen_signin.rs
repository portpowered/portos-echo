//! T3: paired HTTP and app-server handoff through the prebuilt Linux bridge.
use super::*;
use reqwest::{Client, StatusCode, Url};

#[path = "screen_signin/embedded.rs"]
mod embedded;

const CODE: &str = "TEST-CODE";
const VERIFY: &str = "https://example.invalid/verify"; // lint-rules: allow-literal fake sign-in URI is displayed only
const EPOCH: &str = "1800000000";

async fn post_action(
    client: &Client,
    screen: SocketAddr,
    action: &Value,
    token: Option<&str>,
    origin: Option<&str>,
) -> StatusCode {
    let mut url = Url::parse("http://127.0.0.1/actions").unwrap();
    url.set_port(Some(screen.port())).unwrap();
    if let Some(token) = token {
        url.query_pairs_mut().append_pair("token", token);
    }
    let mut request = client.post(url).json(action);
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    request.send().await.unwrap().status()
}

async fn health_snapshot(path: &Path) -> Value {
    let rows = trace(path);
    let address = rows[0]["health_addr"]
        .as_str()
        .or_else(|| rows.iter().find(|row| row["event"] == "bridge.started")?["health_addr"].as_str())
        .unwrap();
    let response = crate::health(address, "GET", "/healthz").await;
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn assert_private(captures: &[&str]) {
    for capture in captures {
        for private in [CODE, VERIFY, "synthetic private error"] {
            assert_eq!(capture.matches(private).count(), 0);
        }
    }
}

async fn state(events: &mut bridge_wire_screen::ScreenEvents, expected: &str) -> Value {
    loop {
        let frame = events.next(expected).await.unwrap().unwrap();
        if frame["state"]["state"] == expected {
            return frame["state"].clone();
        }
    }
}

fn relink_state(message: &str, muted: bool) -> Value {
    json!({"state":"open_ai_relink","message":message,"starting":false,"muted":muted})
}

/// Check the lifetime-scoped id, then normalize it to `attempt-N` for exact comparison.
fn attempt_id(state: &mut Value, number: u64) -> String {
    let id = state["attempt_id"].as_str().unwrap().to_owned();
    let token = id.strip_prefix(&format!("attempt-{number}-")).unwrap();
    assert_eq!(token.len(), 16);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    state["attempt_id"] = json!(format!("attempt-{number}"));
    id
}
