//! The embedded app server as the gate spike launches it: the product's
//! local-route restrictions, minus `mcp_servers = {}`, plus each case's own
//! MCP or apps keys. Delegated-thread settings mirror `ThreadSettings` with
//! no `mcp_servers` key and the case's namespace declared direct.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_codex::{
    codex_protocol::Message,
    codex_supervisor::{HomeMode, Supervisor, SupervisorConfig},
};
use echo_config::LiveMode;
use echo_contracts::secret::Secret;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub(super) type Io = echo_codex::codex_supervisor::LocalIo;
const MODEL: &str = "gpt-6.1-sol";
/// Thread item types that carry a tool call.
const TOOL_ITEMS: [&str; 3] = ["mcpToolCall", "dynamicToolCall", "functionCallOutput"];

/// What the product's `restrictions` switch off. `features.apps` is per case.
const OFF: [&str; 18] = [
    "features.plugins",
    "features.recommended_plugins",
    "features.remote_models",
    "features.api_key_model_discovery",
    "features.remote_control",
    "features.skill_search",
    "cloud.skills.enabled",
    "analytics.enabled",
    "feedback.enabled",
    "features.multi_agent",
    "features.multi_agent_v2",
    "features.goals",
    "tools.experimental_request_user_input.enabled",
    "features.shell_tool",
    "features.unified_exec",
    "tools.update_plan.enabled",
    "check_for_update_on_startup",
    // A loopback provider never needs zstd bodies.
    "features.enable_request_compression",
];

pub(super) fn namespaces(namespace: &str) -> Value {
    json!(["web", "functions", namespace])
}

/// Launch overrides. There is no `mcp_servers` key: a launch-layer table would
/// mask what `config/batchWrite` adds to `config.toml`.
pub(super) fn overrides(
    origin: &str,
    apps: bool,
    namespace: &str,
    extra: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let provider = format!(
        "{{name=\"local\",base_url=\"{origin}/v1\",wire_api=\"responses\",requires_openai_auth=true,\
         supports_standalone_web_search=true,experimental_bearer_token=\"dummy-local-only\"}}"
    );
    let mut values = vec![
        ("model_provider".to_owned(), "\"local\"".to_owned()),
        ("model_providers.local".to_owned(), provider),
        ("features.apps".to_owned(), apps.to_string()),
    ];
    values.extend(OFF.iter().map(|key| ((*key).to_owned(), "false".to_owned())));
    for (key, value) in [
        ("features.skip_host_skill_discovery", "true".to_owned()),
        (
            "features.code_mode.direct_only_tool_namespaces",
            namespaces(namespace).to_string(),
        ),
        ("web_search", "\"live\"".to_owned()),
        ("cli_auth_credentials_store", "\"file\"".to_owned()),
        ("features.code_mode_host", "false".to_owned()),
        ("features.network_proxy.enabled", "false".to_owned()),
    ] {
        values.push((key.to_owned(), value));
    }
    values.extend(extra);
    values
}

/// Start one embedded generation and admit its account. `ChatGPT` mode uses the
/// harness's synthetic store; API-key mode logs in with the local dummy key.
pub(super) async fn launch(root: &Path, chatgpt: bool, overrides: Vec<(String, String)>) -> Supervisor {
    // The API-key home is a sibling of the base, so both live under the temp root.
    let home = &root.join("home");
    if chatgpt {
        let lease = crate::pinned_media::auth::chatgpt_home(home);
        std::fs::write(lease.path().join("auth.json"), synthetic_auth()).unwrap();
    }
    let mut config = SupervisorConfig::new(home.clone());
    config.home_mode = if chatgpt { HomeMode::Chatgpt } else { HomeMode::ApiKey };
    config.config_overrides = overrides;
    config.max_notifications = 4096;
    config.request_timeout = Duration::from_secs(20);
    let mut supervisor = Supervisor::new_local(config, echo_codex_embed::Embedded).unwrap();
    supervisor.start().await.unwrap();
    let key = Secret::new("dummy-local-only".to_owned());
    let (mode, key) = if chatgpt {
        (LiveMode::Chatgpt, None)
    } else {
        (LiveMode::ApiKey, Some(&key))
    };
    let io = supervisor.io().unwrap();
    // The raw read names the transport error that admission folds away.
    let read = call(io, "account/read", &json!({"refreshToken":false})).await;
    assert!(read.is_ok(), "account read: {read:?}");
    let admitted = echo_signin::signin_codex::authenticate(io, mode, key).await;
    assert!(admitted.is_ok(), "account admission: {admitted:?}");
    supervisor
}

/// A non-expiring synthetic `ChatGPT` store, as the harness's auth fixture builds it.
fn synthetic_auth() -> Vec<u8> {
    let claims = json!({"exp":4_000_000_000_u64,"email":"local@example.invalid",
        "https://api.openai.com/auth":{"chatgpt_account_id":"synthetic-local","chatgpt_plan_type":"plus"}}); // lint-rules: allow-literal inert synthetic JWT claim key
    let token = format!("e30.{}.synthetic", URL_SAFE_NO_PAD.encode(claims.to_string()));
    serde_json::to_vec(&json!({"auth_mode":"chatgpt","OPENAI_API_KEY":null,
        "tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-refresh",
            "account_id":"synthetic-local"},"last_refresh":"2099-01-01T00:00:00Z"}))
    .unwrap()
}

pub(super) async fn call(io: &mut Io, method: &str, params: &Value) -> Result<Value, String> {
    let id = io
        .begin_request(method, params)
        .map_err(|error| format!("{method}: {error:?}"))?;
    io.wait_reply(&id).await.map_err(|error| format!("{method}: {error:?}"))
}

/// `ThreadSettings` without `mcp_servers`, with the case's namespace direct.
pub(super) async fn start_thread(io: &mut Io, namespace: &str) -> String {
    let params = json!({"model":MODEL,"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only",
    "environments":[],"dynamicTools":[],"config":{
        "features.view_image": false,
        "features.shell_tool": false,
        "features.unified_exec": false,
        "features.multi_agent": false,
        "features.multi_agent_v2": false,
        "agents.enabled": false,
        "features.goals": false,
        "tools.experimental_request_user_input.enabled": false,
        "tools.update_plan.enabled": false,
        "features.code_mode.direct_only_tool_namespaces": namespaces(namespace),
        "web_search": "live",
        "skills.include_instructions": false,
    }});
    let started = call(io, "thread/start", &params).await.unwrap();
    started["thread"]["id"].as_str().unwrap().to_owned()
}

/// Run one turn to completion. Every server request is recorded by method and
/// declined, so an unexpected approval cannot stall the turn. The returned
/// turn carries `toolItems`: each completed tool item's shape, as the bridge's
/// trace reads it (Task 13 keys connection rows on it).
pub(super) async fn turn(io: &mut Io, thread: &str, marker: &str, requests: &mut Vec<String>) -> Value {
    let input = json!([{"type":"text","text":format!("Fixture turn {marker}.")}]);
    call(io, "turn/start", &json!({"threadId":thread,"input":input}))
        .await
        .unwrap();
    let mut items = Vec::new();
    loop {
        match io.next_event().await.unwrap() {
            Message::Notification { method, params, .. } if method == "turn/completed" => {
                let mut turn = params["turn"].clone();
                turn["toolItems"] = Value::Array(items);
                return turn;
            }
            Message::Notification { method, params, .. } if method == "item/completed" => {
                let item = &params["item"];
                if TOOL_ITEMS.contains(&item["type"].as_str().unwrap_or_default()) {
                    items.push(
                        json!({"type":item["type"], "server":item["server"], "tool":item["tool"],
                        "namespace":item["namespace"], "name":item["name"], "status":item["status"]}),
                    );
                }
            }
            Message::Request { id, method, .. } => {
                requests.push(method);
                io.respond(&id, &json!({"decision":"decline","action":"decline","content":null}))
                    .unwrap();
            }
            _ => (),
        }
    }
}
