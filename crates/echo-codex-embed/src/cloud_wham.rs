//! [`CloudTasks`] over the signed-in `ChatGPT` account in a Codex home, through
//! upstream's backend and cloud-tasks clients (`/backend-api/wham/…`).
//!
//! The client owns its own `AuthManager` over the home the app server uses,
//! built the way `codex cloud` builds one, on first use. Codex serializes
//! credential commits between holders of one home, and a 401 reloads
//! `auth.json` before it refreshes. This path never logs in, logs out or
//! writes auth, and never logs. Create and list call the backend client
//! directly: upstream's `HttpClient` appends their ids to `error.log` in the
//! process directory and reads `CODEX_STARTING_DIFF` for create.
use crate::cloud::{
    CloudEnvironment, CloudError, CloudFuture, CloudTaskDetail, CloudTaskRow, CloudTasks, CreatedCloudTask, DiffCounts,
    task_url,
};
use codex_app_server_client::legacy_core::config::{Config, ConfigBuilder};
use codex_backend_client::{Client as Backend, TaskListItem};
use codex_cloud_tasks_client::{AttemptStatus, CloudBackend, HttpClient, TaskId, TaskStatus};
use codex_config::LoaderOverrides;
use codex_http_client::{ClientRouteClass, RouteAwareClientPool};
use codex_login::{AuthManager, CodexAuth, default_client::get_codex_user_agent};
use codex_model_provider::{ClientAuth, auth_provider_from_auth_manager};
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_cli::CliConfigOverrides;
use http::HeaderMap;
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
    backend: Backend,
    tasks: HttpClient,
    environments: RouteAwareClientPool,
    auth: ClientAuth,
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
        let url = format!("{}/wham/environments", connected.base_url);
        let mut headers = HeaderMap::new();
        if let Ok(agent) = get_codex_user_agent().parse() {
            headers.insert(http::header::USER_AGENT, agent);
        }
        let selected = connected
            .auth
            .resolve(&headers)
            .await
            .map_err(|_| CloudError::NotSignedIn)?;
        let headers = selected
            .auth
            .apply_auth_headers(headers)
            .await
            .map_err(|_| CloudError::NotSignedIn)?;
        let response = connected
            .environments
            .get(url.as_str())
            .headers(headers)
            .send()
            .await
            .map_err(|_| CloudError::Unavailable)?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(CloudError::from_status(status));
        }
        let body = response.text().await.map_err(|_| CloudError::Unavailable)?;
        let rows: Vec<Value> = serde_json::from_str(&body).map_err(|_| CloudError::Unavailable)?;
        rows.iter().map(environment).collect()
    }

    async fn start_once(&self, env_id: &str, brief: &str, branch: &str) -> Result<CreatedCloudTask, CloudError> {
        let connected = self.connected().await?;
        // Upstream's `create_task` body with one attempt and no QA mode (design section 2).
        let body = json!({
            "new_task": {"environment_id": env_id, "branch": branch, "run_environment_in_qa_mode": false},
            "input_items": [{"type": "message", "role": "user", "content": [{"content_type": "text", "text": brief}]}],
        });
        let id = connected
            .backend
            .create_task(body)
            .await
            .map_err(|error| upstream(&error))?;
        Ok(CreatedCloudTask {
            url: task_url(&connected.base_url, &id),
            id,
        })
    }

    async fn tasks_once(&self, env_id: Option<&str>, limit: u8) -> Result<Vec<CloudTaskRow>, CloudError> {
        let connected = self.connected().await?;
        let page = connected
            .backend
            .list_tasks(Some(i32::from(limit)), Some("current"), env_id, None)
            .await
            .map_err(|error| upstream(&error))?;
        Ok(page
            .items
            .into_iter()
            .take(usize::from(limit))
            .map(|item| row(&connected.base_url, item))
            .collect())
    }

    async fn task_once(&self, id: &str) -> Result<CloudTaskDetail, CloudError> {
        let connected = self.connected().await?;
        let task = TaskId(id.to_owned());
        let summary = connected
            .tasks
            .get_task_summary(task.clone())
            .await
            .map_err(|error| CloudError::from_upstream(&error.to_string()))?;
        let text = connected
            .tasks
            .get_task_text(task)
            .await
            .map_err(|error| CloudError::from_upstream(&error.to_string()))?;
        let skip = text.messages.len().saturating_sub(MESSAGES);
        Ok(CloudTaskDetail {
            url: task_url(&connected.base_url, &summary.id.0),
            id: summary.id.0,
            title: summary.title,
            status: task_status(&summary.status),
            attempt_status: attempt_status(text.attempt_status),
            messages: text
                .messages
                .into_iter()
                .skip(skip)
                .map(|message| message.chars().take(MESSAGE_CHARS).collect())
                .collect(),
            diff: DiffCounts {
                files_changed: summary.summary.files_changed,
                lines_added: summary.summary.lines_added,
                lines_removed: summary.summary.lines_removed,
            },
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
    auth.set_provider(Arc::clone(&provider))
        .map_err(|_| CloudError::Unavailable)?;
    let backend = Backend::new_without_redirects(base_url.clone(), factory.clone())
        .with_auth_provider(provider)
        .map_err(|_| CloudError::Unavailable)?
        .with_user_agent(get_codex_user_agent());
    Ok(Connected {
        tasks: HttpClient::from_backend(base_url.clone(), backend.clone()),
        backend,
        environments: RouteAwareClientPool::new_without_redirects_or_request_logging(factory, ClientRouteClass::Api),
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

/// The backend client's errors name the status in their text.
fn upstream(error: &anyhow::Error) -> CloudError {
    CloudError::from_upstream(&format!("{error:#}"))
}

fn environment(row: &Value) -> Result<CloudEnvironment, CloudError> {
    Ok(CloudEnvironment {
        id: row["id"].as_str().ok_or(CloudError::Unavailable)?.to_owned(),
        label: row["label"].as_str().map(str::to_owned),
        pinned: row["is_pinned"].as_bool().unwrap_or(false),
    })
}

/// A list item, with upstream's status and diff-count rules.
fn row(base_url: &str, item: TaskListItem) -> CloudTaskRow {
    let display = item.task_status_display.as_ref();
    let latest = display.and_then(|display| display.get("latest_turn_status_display"));
    let stat = |key: &str| {
        latest
            .and_then(|latest| latest["diff_stats"][key].as_u64())
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0)
    };
    let turn = latest.and_then(|latest| latest["turn_status"].as_str());
    let state = display.and_then(|display| display.get("state")).and_then(Value::as_str);
    CloudTaskRow {
        url: task_url(base_url, &item.id),
        id: item.id,
        title: item.title,
        status: list_status(turn, state),
        updated_at: item.updated_at.or(item.created_at).and_then(rfc3339),
        environment_label: display
            .and_then(|display| display.get("environment_label"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        diff: DiffCounts {
            files_changed: stat("files_modified"),
            lines_added: stat("lines_added"),
            lines_removed: stat("lines_removed"),
        },
    }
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

fn task_status(status: &TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::Ready => "ready",
        TaskStatus::Applied => "applied",
        TaskStatus::Error => "error",
    }
}

fn attempt_status(status: AttemptStatus) -> &'static str {
    match status {
        AttemptStatus::Pending => "pending",
        AttemptStatus::InProgress => "in_progress",
        AttemptStatus::Completed => "completed",
        AttemptStatus::Failed => "failed",
        AttemptStatus::Cancelled => "cancelled",
        AttemptStatus::Unknown => "unknown",
    }
}

#[cfg(test)]
#[path = "cloud_wham_tests.rs"]
mod tests;
