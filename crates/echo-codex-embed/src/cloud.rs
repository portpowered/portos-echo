//! Codex Cloud tasks for the voice tools (design 2026-12-02-cloud-workers.md
//! section 4). The bridge sees this Echo-owned trait and plain structs; the
//! upstream client and its credentials stay inside this crate. No value here
//! carries a token, an account ID or a raw backend body.
use std::{future::Future, pin::Pin};

/// One cloud call's outcome.
pub type CloudFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, CloudError>> + Send + 'a>>;

/// A fixed failure category; never the backend's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudError {
    /// No `ChatGPT` sign-in in the home, API-key sign-in, or a 401/403.
    NotSignedIn,
    /// The plan's Codex allowance is spent (402/429).
    QuotaExhausted,
    /// The task or environment does not exist (404).
    NotFound,
    /// Any other HTTP status.
    Http(u16),
    /// No response: transport, decode or client setup failure.
    Unavailable,
}

impl CloudError {
    /// The tool error code the voice agent speaks from.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::NotSignedIn => "not_signed_in",
            Self::QuotaExhausted => "quota_exhausted",
            Self::NotFound => "not_found",
            Self::Http(_) => "http_error",
            Self::Unavailable => "unavailable",
        }
    }

    /// Categorize an upstream error by the status its text names, never by its body.
    pub(crate) fn from_upstream(text: &str) -> Self {
        status_in(text).map_or(Self::Unavailable, Self::from_status)
    }

    /// Categorize a failed response's status.
    pub(crate) fn from_status(status: u16) -> Self {
        match status {
            401 | 403 => Self::NotSignedIn,
            402 | 429 => Self::QuotaExhausted,
            404 => Self::NotFound,
            status => Self::Http(status),
        }
    }
}

/// The status in upstream's `"<METHOD> <url> failed: <status> ..."` errors.
/// Wrapped errors (`"list_tasks failed: GET u failed: 404 ..."`) name it after a later marker.
fn status_in(text: &str) -> Option<u16> {
    const MARKER: &str = " failed: ";
    text.match_indices(MARKER).find_map(|(at, _)| {
        let digits = text.get(at + MARKER.len()..at + MARKER.len() + 3)?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    })
}

/// One Codex Cloud environment the signed-in workspace can run tasks in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudEnvironment {
    pub id: String,
    pub label: Option<String>,
    pub pinned: bool,
}

/// One recent task, as the list reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTaskRow {
    pub id: String,
    pub title: String,
    /// `pending`, `ready`, `applied` or `error`.
    pub status: &'static str,
    /// RFC 3339, when the backend reports it.
    pub updated_at: Option<String>,
    pub environment_label: Option<String>,
    pub diff: DiffCounts,
    pub url: String,
}

/// One task read back: status, attempt status and the latest assistant messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudTaskDetail {
    pub id: String,
    pub title: String,
    pub status: &'static str,
    /// `pending`, `in_progress`, `completed`, `failed`, `cancelled` or `unknown`.
    pub attempt_status: &'static str,
    pub messages: Vec<String>,
    pub diff: DiffCounts,
    pub url: String,
}

/// The size of a task's diff; the diff itself never reaches speech.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiffCounts {
    pub files_changed: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
}

/// A task the backend accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedCloudTask {
    pub id: String,
    pub url: String,
}

/// Codex Cloud under the signed-in `ChatGPT` account: start, list and read.
/// There is no stop or apply (design section 1).
pub trait CloudTasks: Send + Sync {
    /// Every environment the workspace offers (`GET /wham/environments`).
    fn environments(&self) -> CloudFuture<'_, Vec<CloudEnvironment>>;
    /// Start one attempt of `brief` on `branch` in environment `env_id`. Not idempotent.
    fn start<'a>(&'a self, env_id: &'a str, brief: &'a str, branch: &'a str) -> CloudFuture<'a, CreatedCloudTask>;
    /// The newest tasks, optionally in one environment.
    fn tasks<'a>(&'a self, env_id: Option<&'a str>, limit: u8) -> CloudFuture<'a, Vec<CloudTaskRow>>;
    /// One task's status and latest messages.
    fn task<'a>(&'a self, id: &'a str) -> CloudFuture<'a, CloudTaskDetail>;
}

/// The browser page for a task, from the backend base URL.
pub(crate) fn task_url(base_url: &str, id: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let root = base.strip_suffix("/backend-api").unwrap_or(base);
    format!("{root}/codex/tasks/{id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_errors_map_by_status_only() {
        let cases = [
            (
                "GET /wham/tasks/list failed: 401 Unauthorized; body=secret",
                "not_signed_in",
            ),
            (
                "list_tasks failed: POST u failed: 429 Too Many Requests; body={}",
                "quota_exhausted",
            ),
            ("get_task_details failed: GET u failed: 404 Not Found", "not_found"),
            ("GET u failed: 503 Service Unavailable", "http_error"),
            ("connection refused", "unavailable"),
        ];
        for (text, code) in cases {
            assert_eq!(CloudError::from_upstream(text).code(), code, "{text}");
        }
        assert_eq!(CloudError::from_upstream("GET u failed: 503 x"), CloudError::Http(503));
    }

    #[test]
    fn task_url_drops_the_backend_suffix() {
        assert_eq!(
            task_url("http://127.0.0.1:9/backend-api/", "task_e_1"),
            "http://127.0.0.1:9/codex/tasks/task_e_1"
        );
    }
}
