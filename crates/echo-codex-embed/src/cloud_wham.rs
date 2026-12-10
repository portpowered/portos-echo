//! [`CloudTasks`] over the signed-in `ChatGPT` account in a Codex home
//! (`/backend-api/wham/…`).
//!
//! The client owns its own `AuthManager` over the home the app server uses,
//! built the way `codex cloud` built one, on first use. Codex serializes
//! credential commits between holders of one home, and a 401 reloads
//! `auth.json` before it refreshes. This path never logs in, logs out or
//! writes auth, and never logs. Codex 0.175 removed its cloud-tasks client and
//! the backend client's task calls; the four requests here keep their paths,
//! queries, bodies and the fields read from their answers (Codex 0.174's
//! `codex-backend-client` and `codex-cloud-tasks-client`).
use crate::cloud::{
    CloudEnvironment, CloudError, CloudFuture, CloudTaskDetail, CloudTaskRow, CloudTasks, CreatedCloudTask, DiffCounts,
    task_url,
};
use codex_app_server_client::legacy_core::config::{Config, ConfigBuilder};
use codex_config::LoaderOverrides;
use codex_http_client::{ClientRouteClass, RouteAwareClientPool};
use codex_login::{AuthManager, CodexAuth, default_client::get_codex_user_agent};
use codex_model_provider::{ClientAuth, auth_provider_from_auth_manager};
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_cli::CliConfigOverrides;
use http::{HeaderMap, Method};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

/// The newest assistant messages a read returns, each at most this many characters.
const MESSAGES: usize = 3;
const MESSAGE_CHARS: usize = 2_000;

/// Codex Cloud for the account signed in to one Codex home.
pub struct Wham {
    home: PathBuf,
    base_url: Option<String>,
    /// Built on first use; dropped when the account stops being admitted.
    connected: Mutex<Option<Arc<Connected>>>,
}

struct Connected {
    base_url: String,
    http: RouteAwareClientPool,
    auth: ClientAuth,
}

impl Connected {
    /// One `wham` request with the account's headers; the answer's JSON.
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, CloudError> {
        let mut headers = HeaderMap::new();
        if let Ok(agent) = get_codex_user_agent().parse() {
            headers.insert(http::header::USER_AGENT, agent);
        }
        let selected = self.auth.resolve(&headers).await.map_err(|_| CloudError::NotSignedIn)?;
        let headers = selected
            .auth
            .apply_auth_headers(headers)
            .await
            .map_err(|_| CloudError::NotSignedIn)?;
        let url = format!("{}/wham/{path}", self.base_url);
        let mut request = self.http.request(method, url.as_str()).headers(headers);
        if !query.is_empty() {
            request = request.query(query);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|_| CloudError::Unavailable)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CloudError::from_status(status));
        }
        let body = response.text().await.map_err(|_| CloudError::Unavailable)?;
        serde_json::from_str(&body).map_err(|_| CloudError::Unavailable)
    }
}

impl Wham {
    /// Cloud tasks for the `ChatGPT` account in `home`, at the configured
    /// `chatgpt_base_url`. Nothing is read until the first call.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            base_url: None,
            connected: Mutex::new(None),
        }
    }

    /// The loopback fake backend of this crate's tests.
    #[cfg(test)]
    pub(crate) fn with_base_url(mut self, base_url: &str) -> Self {
        self.base_url = Some(base_url.trim_end_matches('/').to_owned());
        self
    }

    async fn connected(&self) -> Result<Arc<Connected>, CloudError> {
        let mut slot = self.connected.lock().await;
        if let Some(connected) = slot.as_ref() {
            return Ok(Arc::clone(connected));
        }
        // Boxed: building the config and auth manager is a ~22 KB future.
        let connected = Arc::new(Box::pin(connect(&self.home, self.base_url.as_deref())).await?);
        *slot = Some(Arc::clone(&connected));
        Ok(connected)
    }

    /// A sign-in failure forgets the client, so the next call reads the home again.
    async fn settle<T>(&self, result: Result<T, CloudError>) -> Result<T, CloudError> {
        if result.as_ref().err() == Some(&CloudError::NotSignedIn) {
            *self.connected.lock().await = None;
        }
        result
    }

    async fn environments_once(&self) -> Result<Vec<CloudEnvironment>, CloudError> {
        let connected = self.connected().await?;
        let rows = connected.call(Method::GET, "environments", &[], None).await?;
        rows.as_array()
            .ok_or(CloudError::Unavailable)?
            .iter()
            .map(environment)
            .collect()
    }

    async fn start_once(&self, env_id: &str, brief: &str, branch: &str) -> Result<CreatedCloudTask, CloudError> {
        let connected = self.connected().await?;
        // Upstream's `create_task` body with one attempt and no QA mode (design section 2).
        let body = json!({
            "new_task": {"environment_id": env_id, "branch": branch, "run_environment_in_qa_mode": false},
            "input_items": [{"type": "message", "role": "user", "content": [{"content_type": "text", "text": brief}]}],
        });
        let created = connected.call(Method::POST, "tasks", &[], Some(&body)).await?;
        // Upstream read `task.id`, else a top-level `id`.
        let id = created["task"]["id"]
            .as_str()
            .or_else(|| created["id"].as_str())
            .ok_or(CloudError::Unavailable)?
            .to_owned();
        Ok(CreatedCloudTask {
            url: task_url(&connected.base_url, &id),
            id,
        })
    }

    async fn tasks_once(&self, env_id: Option<&str>, limit: u8) -> Result<Vec<CloudTaskRow>, CloudError> {
        let connected = self.connected().await?;
        let limit_text = limit.to_string();
        let mut query = vec![("limit", limit_text.as_str()), ("task_filter", "current")];
        query.extend(env_id.map(|env_id| ("environment_id", env_id)));
        let page = connected.call(Method::GET, "tasks/list", &query, None).await?;
        let listed = page["items"].as_array().ok_or(CloudError::Unavailable)?;
        listed
            .iter()
            .take(usize::from(limit))
            .map(|item| row(&connected.base_url, item))
            .collect()
    }

    async fn task_once(&self, id: &str) -> Result<CloudTaskDetail, CloudError> {
        let connected = self.connected().await?;
        let details = connected.call(Method::GET, &format!("tasks/{id}"), &[], None).await?;
        let task = details["task"].as_object().ok_or(CloudError::Unavailable)?;
        let display = details
            .get("task_status_display")
            .or_else(|| task.get("task_status_display"))
            .filter(|display| display.is_object());
        let latest = display.and_then(|display| display.get("latest_turn_status_display"));
        let state = display.and_then(|display| display.get("state")).and_then(Value::as_str);
        let mut diff = diff_stats(latest);
        if diff == DiffCounts::default()
            && let Some(unified) = turns(&details).find_map(unified_diff)
        {
            diff = diff_counts(unified);
        }
        let messages: Vec<String> = turns(&details).flat_map(assistant_texts).collect();
        let skip = messages.len().saturating_sub(MESSAGES);
        Ok(CloudTaskDetail {
            url: task_url(&connected.base_url, id),
            id: id.to_owned(),
            title: task
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("<untitled>")
                .to_owned(),
            status: list_status(latest.and_then(|latest| latest["turn_status"].as_str()), state),
            attempt_status: attempt_status(details["current_assistant_turn"]["turn_status"].as_str()),
            messages: messages
                .into_iter()
                .skip(skip)
                .map(|message| message.chars().take(MESSAGE_CHARS).collect())
                .collect(),
            diff,
        })
    }
}

impl CloudTasks for Wham {
    fn environments(&self) -> CloudFuture<'_, Vec<CloudEnvironment>> {
        Box::pin(async move { self.settle(self.environments_once().await).await })
    }

    fn start<'a>(&'a self, env_id: &'a str, brief: &'a str, branch: &'a str) -> CloudFuture<'a, CreatedCloudTask> {
        Box::pin(async move { self.settle(self.start_once(env_id, brief, branch).await).await })
    }

    fn tasks<'a>(&'a self, env_id: Option<&'a str>, limit: u8) -> CloudFuture<'a, Vec<CloudTaskRow>> {
        Box::pin(async move { self.settle(self.tasks_once(env_id, limit).await).await })
    }

    fn task<'a>(&'a self, id: &'a str) -> CloudFuture<'a, CloudTaskDetail> {
        Box::pin(async move { self.settle(self.task_once(id).await).await })
    }
}

/// The account's clients, as `codex cloud` builds them, without a runtime agent.
async fn connect(home: &Path, base_override: Option<&str>) -> Result<Connected, CloudError> {
    let config = config(home).await?;
    let base_url = base_override.map_or_else(|| normalize(&config.chatgpt_base_url), str::to_owned);
    let mut auth_config = config.auth_config();
    auth_config.chatgpt_base_url = Some(base_url.clone());
    let manager = AuthManager::shared_for_auxiliary_client(auth_config)
        .await
        .map_err(|_| CloudError::NotSignedIn)?;
    // API-key sign-in has no Codex Cloud (design section 1).
    let account = manager
        .auth()
        .await
        .filter(CodexAuth::uses_codex_backend)
        .ok_or(CloudError::NotSignedIn)?;
    let (mut auth, factory) = ClientAuth::for_auth(&account, None, config.http_client_factory(), &HeaderMap::new())
        .await
        .map_err(|_| CloudError::NotSignedIn)?;
    let provider = auth_provider_from_auth_manager(Arc::clone(&manager), &account);
    auth.set_provider(provider).map_err(|_| CloudError::Unavailable)?;
    Ok(Connected {
        http: RouteAwareClientPool::new_without_redirects_or_request_logging(factory, ClientRouteClass::Api),
        auth,
        base_url,
    })
}

/// The home's Codex config, as the app server loads it, with the Echo's file credential store.
async fn config(home: &Path) -> Result<Config, CloudError> {
    let cli_overrides = CliConfigOverrides {
        raw_overrides: vec!["cli_auth_credentials_store=\"file\"".to_owned()],
    }
    .parse_overrides()
    .map_err(|_| CloudError::Unavailable)?;
    let loader_overrides = LoaderOverrides {
        default_cwd: Some(AbsolutePathBuf::from_absolute_path(home).map_err(|_| CloudError::Unavailable)?),
        ignore_project_config: true,
        ignore_user_and_project_exec_policy_rules: true,
        ..LoaderOverrides::default()
    };
    ConfigBuilder::default()
        .codex_home(home.to_path_buf())
        .cli_overrides(cli_overrides)
        .loader_overrides(loader_overrides)
        .without_project_context()
        .build()
        .await
        .map_err(|_| CloudError::Unavailable)
}

/// Upstream's base URL normalization: `ChatGPT` hosts serve the `wham` paths under `/backend-api`.
fn normalize(base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let chatgpt = base.starts_with("https://chatgpt.com") || base.starts_with("https://chat.openai.com");
    if chatgpt && !base.contains("/backend-api") {
        format!("{base}/backend-api")
    } else {
        base.to_owned()
    }
}

fn environment(row: &Value) -> Result<CloudEnvironment, CloudError> {
    Ok(CloudEnvironment {
        id: row["id"].as_str().ok_or(CloudError::Unavailable)?.to_owned(),
        label: row["label"].as_str().map(str::to_owned),
        pinned: row["is_pinned"].as_bool().unwrap_or(false),
    })
}

/// A list item, with upstream's status and diff-count rules. `id` and `title` are required.
fn row(base_url: &str, item: &Value) -> Result<CloudTaskRow, CloudError> {
    let text = |key: &str| item[key].as_str().map(str::to_owned).ok_or(CloudError::Unavailable);
    let id = text("id")?;
    let display = item.get("task_status_display").filter(|display| display.is_object());
    let latest = display.and_then(|display| display.get("latest_turn_status_display"));
    let turn = latest.and_then(|latest| latest["turn_status"].as_str());
    let state = display.and_then(|display| display.get("state")).and_then(Value::as_str);
    Ok(CloudTaskRow {
        url: task_url(base_url, &id),
        title: text("title")?,
        id,
        status: list_status(turn, state),
        updated_at: item["updated_at"]
            .as_f64()
            .or_else(|| item["created_at"].as_f64())
            .and_then(rfc3339),
        environment_label: display
            .and_then(|display| display.get("environment_label"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        diff: diff_stats(latest),
    })
}

/// The latest turn's `diff_stats`; a missing or negative count is 0.
fn diff_stats(latest: Option<&Value>) -> DiffCounts {
    let stat = |key: &str| {
        latest
            .and_then(|latest| latest["diff_stats"][key].as_u64())
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0)
    };
    DiffCounts {
        files_changed: stat("files_modified"),
        lines_added: stat("lines_added"),
        lines_removed: stat("lines_removed"),
    }
}

/// The details' diff turn, then its assistant turn, when present.
fn turns(details: &Value) -> impl Iterator<Item = &Value> {
    ["current_diff_task_turn", "current_assistant_turn"]
        .into_iter()
        .filter_map(|key| details.get(key).filter(|turn| turn.is_object()))
}

/// The array at `key`, or nothing.
fn items<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

/// A turn's first `output_diff` item's diff, or a `pr` item's `output_diff.diff`.
fn unified_diff(turn: &Value) -> Option<&str> {
    items(turn, "output_items").find_map(|item| {
        let diff = match item["type"].as_str() {
            Some("output_diff") => item["diff"].as_str(),
            Some("pr") => item["output_diff"]["diff"].as_str(),
            _ => None,
        };
        diff.filter(|diff| !diff.is_empty())
    })
}

/// Upstream's count of a unified diff: `diff --git` headers, then `+` and `-` lines.
fn diff_counts(diff: &str) -> DiffCounts {
    let mut counts = DiffCounts::default();
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            counts.files_changed += 1;
        } else if !(line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@")) {
            match line.as_bytes().first() {
                Some(b'+') => counts.lines_added += 1,
                Some(b'-') => counts.lines_removed += 1,
                _ => {}
            }
        }
    }
    if counts.files_changed == 0 && !diff.trim().is_empty() {
        counts.files_changed = 1;
    }
    counts
}

/// A turn's `message` output texts, then its worklog's assistant texts.
fn assistant_texts(turn: &Value) -> Vec<String> {
    let outputs = items(turn, "output_items")
        .filter(|item| item["type"] == "message")
        .flat_map(|item| items(item, "content"));
    let worklog = items(&turn["worklog"], "messages")
        .filter(|message| {
            message["author"]["role"]
                .as_str()
                .is_some_and(|role| role.eq_ignore_ascii_case("assistant"))
        })
        .flat_map(|message| items(&message["content"], "parts"));
    outputs
        .chain(worklog)
        .filter_map(fragment_text)
        .map(str::to_owned)
        .collect()
}

/// A non-blank string fragment, or the non-empty text of a `text` fragment.
fn fragment_text(fragment: &Value) -> Option<&str> {
    if let Some(raw) = fragment.as_str() {
        return (!raw.trim().is_empty()).then_some(raw);
    }
    let is_text = fragment["content_type"]
        .as_str()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("text"));
    fragment["text"].as_str().filter(|text| is_text && !text.is_empty())
}

/// Upstream's `map_status`: the latest turn decides, else the task state.
fn list_status(turn: Option<&str>, state: Option<&str>) -> &'static str {
    let status = turn.map_or_else(
        || state.unwrap_or("pending"),
        |turn| match turn {
            "completed" => "ready",
            "failed" | "cancelled" => "error",
            _ => "pending",
        },
    );
    match status {
        "ready" => "ready",
        "applied" => "applied",
        "error" => "error",
        _ => "pending",
    }
}

fn rfc3339(seconds: f64) -> Option<String> {
    if !seconds.is_finite() {
        return None;
    }
    // Whole seconds are enough for "updated a minute ago".
    let whole = format!("{:.0}", seconds.floor()).parse::<i64>().ok()?;
    chrono::DateTime::<chrono::Utc>::from_timestamp(whole, 0).map(|time| time.to_rfc3339())
}

/// Upstream's attempt status: anything but these four reads as pending.
fn attempt_status(turn_status: Option<&str>) -> &'static str {
    match turn_status {
        Some("failed") => "failed",
        Some("completed") => "completed",
        Some("in_progress") => "in_progress",
        _ => "pending",
    }
}

#[cfg(test)]
#[path = "cloud_wham_tests.rs"]
mod tests;
