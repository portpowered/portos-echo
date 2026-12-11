//! The four Codex Cloud voice tools (design 2026-12-02-cloud-workers.md
//! section 2): list environments, start a task, list tasks and read one.
//! Dispatch only: no stop, no apply and no completion wake. The backend is the
//! source of truth; the bridge keeps no job store, only this call's starts so a
//! repeated start in one run returns the first task. Results carry fixed error
//! codes, never a token, an account ID or a backend body.
use crate::bridge_trace::Trace;
use echo_agent_api::{ToolResult, ToolSpec};
use echo_codex_embed::{CloudEnvironment, CloudError, CloudTaskDetail, CloudTaskRow, CloudTasks, Wham};
use echo_config::{BridgeConfig, LiveMode};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Weak};
use tokio::sync::Mutex;

pub(crate) const ENVIRONMENTS: &str = "codex_cloud_environments";
pub(crate) const START: &str = "codex_cloud_start";
pub(crate) const TASKS: &str = "codex_cloud_tasks";
pub(crate) const TASK: &str = "codex_cloud_task";
/// Every cloud tool name; the runner catalog reserves them.
pub(crate) const NAMES: [&str; 4] = [ENVIRONMENTS, START, TASKS, TASK];

const DEFAULT_BRANCH: &str = "main";
const DEFAULT_LIMIT: u8 = 5;
const MAX_LIMIT: u8 = 20;
const BRIEF_CHARS: usize = 8_000;
const NAME_CHARS: usize = 255;

const RUNNER_GUIDANCE: &str = "Codex Cloud: when the user asks for coding work to run remotely, call \
codex_cloud_start with a self-contained brief and, if they named one, the environment and branch. Use \
codex_cloud_tasks and codex_cloud_task to report progress: speak the status, the counts and a short summary, never \
a diff or a URL. When a tool returns environments with environment_ambiguous or environment_not_found, ask which \
one. Nothing can stop or apply a task from the Echo: if asked, say so, name the task, and tell the user to stop it \
at chatgpt.com/codex.";
const VOICE_GUIDANCE: &str = "Hand off a request to start, list or check Codex Cloud tasks and wait for its result.";

/// One task started in this call, for the duplicate guard.
struct Started {
    run: Option<Weak<()>>,
    env_id: String,
    brief: String,
    reply: Value,
}

/// The cloud tools of one bridge; each call gets its own duplicate guard.
#[derive(Clone)]
pub(crate) struct Cloud {
    tasks: Arc<dyn CloudTasks>,
    started: Arc<Mutex<Vec<Started>>>,
    trace: Option<Trace>,
}

impl Cloud {
    pub(crate) fn new(tasks: Arc<dyn CloudTasks>, trace: Option<Trace>) -> Self {
        Self {
            tasks,
            started: Arc::default(),
            trace,
        }
    }

    /// Offered when `codex.cloud_tasks` is on, with a Codex home, in `ChatGPT`
    /// mode; API-key sign-in has no Codex Cloud. The client (and its sign-in)
    /// is kept across calls.
    pub(crate) fn offered(config: &BridgeConfig, trace: &Trace, previous: Option<Self>) -> Option<Self> {
        let home = config
            .codex
            .home
            .as_ref()
            .filter(|_| config.codex.cloud_tasks && config.live.mode == LiveMode::Chatgpt)?;
        let tasks = previous.map_or_else(|| Arc::new(Wham::new(home)) as Arc<dyn CloudTasks>, |cloud| cloud.tasks);
        Some(Self::new(tasks, Some(trace.clone())))
    }

    /// The same client with an empty duplicate guard, for one call's session.
    #[must_use]
    pub(crate) fn for_call(&self) -> Self {
        Self::new(Arc::clone(&self.tasks), self.trace.clone())
    }

    /// Answer `name` if it is a cloud tool; `run` is the call's run token.
    pub(crate) async fn call(&self, name: &str, args: &Value, run: Option<&Arc<()>>) -> Option<ToolResult> {
        let result = match name {
            ENVIRONMENTS => self.environments(args).await,
            START => self.start(args, run).await,
            TASKS => self.tasks(args).await,
            TASK => self.task(args).await,
            _ => return None,
        };
        let outcome = match &result {
            Ok(_) => "ok",
            Err(failure) => failure.code(),
        };
        self.record(name, outcome);
        Some(result.unwrap_or_else(Failure::into_result))
    }

    async fn environments(&self, args: &Value) -> Result<ToolResult, Failure> {
        fields(args, &[])?;
        let environments = self.listed().await?;
        Ok(success(json!({ "environments": listing(&environments) })))
    }

    async fn start(&self, args: &Value, run: Option<&Arc<()>>) -> Result<ToolResult, Failure> {
        let object = fields(args, &["brief", "environment", "branch"])?;
        let brief = text(object, "brief", BRIEF_CHARS)?.ok_or(Failure::Invalid)?;
        let branch = text(object, "branch", NAME_CHARS)?.unwrap_or(DEFAULT_BRANCH);
        let requested = text(object, "environment", NAME_CHARS)?;
        let environment = choose(&self.listed().await?, requested)?;
        // Held across the start, so a parallel repeat waits and finds the first.
        let mut started = self.started.lock().await;
        let same_run = |entry: &Started| match (&entry.run, run) {
            (Some(earlier), Some(run)) => Weak::ptr_eq(earlier, &Arc::downgrade(run)),
            (None, None) => true,
            _ => false,
        };
        if let Some(first) = started
            .iter()
            .find(|entry| same_run(entry) && entry.env_id == environment.id && entry.brief == brief)
        {
            let mut reply = first.reply.clone();
            reply["duplicate"] = json!(true);
            return Ok(success(reply));
        }
        let created = self.tasks.start(&environment.id, brief, branch).await?;
        let reply = json!({ "task_id": created.id, "environment": label(&environment), "branch": branch,
            "url": created.url, "duplicate": false });
        started.push(Started {
            run: run.map(Arc::downgrade),
            env_id: environment.id,
            brief: brief.to_owned(),
            reply: reply.clone(),
        });
        Ok(success(reply))
    }

    async fn tasks(&self, args: &Value) -> Result<ToolResult, Failure> {
        let object = fields(args, &["environment", "limit"])?;
        let limit = match object.get("limit") {
            None => DEFAULT_LIMIT,
            Some(value) => value
                .as_u64()
                .and_then(|limit| u8::try_from(limit).ok())
                .filter(|limit| (1..=MAX_LIMIT).contains(limit))
                .ok_or(Failure::Invalid)?,
        };
        let environment = match text(object, "environment", NAME_CHARS)? {
            Some(requested) => Some(choose(&self.listed().await?, Some(requested))?),
            None => None,
        };
        let rows = self
            .tasks
            .tasks(environment.as_ref().map(|env| env.id.as_str()), limit)
            .await?;
        Ok(success(json!({ "tasks": rows.iter().map(row).collect::<Vec<_>>() })))
    }

    async fn task(&self, args: &Value) -> Result<ToolResult, Failure> {
        let object = fields(args, &["task_id"])?;
        let id = text(object, "task_id", 128)?.ok_or(Failure::Invalid)?;
        Ok(success(detail(&self.read_task(id).await?)))
    }

    pub(crate) fn valid_task_id(id: &str) -> bool {
        // The ID becomes a URL path segment upstream.
        (1..=128).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    }

    async fn read_task(&self, id: &str) -> Result<CloudTaskDetail, Failure> {
        if !Self::valid_task_id(id) {
            return Err(Failure::Invalid);
        }
        Ok(self.tasks.task(id).await?)
    }

    pub(crate) async fn task_status(&self, id: &str) -> Option<&'static str> {
        let task = self.read_task(id).await.ok()?;
        (task.id == id).then_some(task.status)
    }

    async fn listed(&self) -> Result<Vec<CloudEnvironment>, Failure> {
        let environments = self.tasks.environments().await?;
        if environments.is_empty() {
            return Err(Failure::NoEnvironments);
        }
        Ok(environments)
    }

    /// A failed trace row never fails the call. Only the tool and outcome code.
    fn record(&self, tool: &str, outcome: &str) {
        let Some(mut trace) = self.trace.clone() else {
            return;
        };
        let run = trace.current_run().ok().flatten();
        let _ = trace.record(
            "cloud.call",
            run.as_deref(),
            json!({ "tool": tool, "outcome": outcome }),
        );
    }
}

/// The schemas the runner sees.
pub(crate) fn specs() -> Vec<ToolSpec> {
    let environment = json!({"type":"string","minLength":1,"maxLength":NAME_CHARS,
        "description":"The environment's label, as the user said it, or its ID."});
    vec![
        spec(
            ENVIRONMENTS,
            "List the user's Codex Cloud environments: each one's ID and label.",
            json!({"type":"object","properties":{},"additionalProperties":false}),
        ),
        spec(
            START,
            "Start one Codex Cloud task: a remote Codex works on the brief in a Codex Cloud environment and its \
             repository. Returns the task ID. With one environment it is used; otherwise name one.",
            json!({"type":"object","properties":{
                "brief":{"type":"string","minLength":1,"maxLength":BRIEF_CHARS,
                    "description":"A self-contained description of the work."},
                "environment":environment,
                "branch":{"type":"string","minLength":1,"maxLength":NAME_CHARS,
                    "description":"The branch to start from; default main."}},
                "required":["brief"],"additionalProperties":false}),
        ),
        spec(
            TASKS,
            "List recent Codex Cloud tasks, newest first: ID, title, status (pending, ready, applied or error), \
             updated time and diff counts.",
            json!({"type":"object","properties":{"environment":environment,
                "limit":{"type":"integer","minimum":1,"maximum":MAX_LIMIT,"description":"Default 5."}},
                "additionalProperties":false}),
        ),
        spec(
            TASK,
            "Read one Codex Cloud task: status, attempt status, the latest messages from its Codex and diff counts.",
            json!({"type":"object","properties":{"task_id":{"type":"string","minLength":1,"maxLength":128}},
                "required":["task_id"],"additionalProperties":false}),
        ),
    ]
}

/// The tools' guidance, appended while they are offered.
pub(crate) fn append_guidance(cloud: Option<&Cloud>, runner: &mut String, voice: &mut String) {
    if cloud.is_some() {
        runner.push_str("\n\n");
        runner.push_str(RUNNER_GUIDANCE);
        voice.push_str("\n\n");
        voice.push_str(VOICE_GUIDANCE);
    }
}

fn spec(name: &str, description: &str, input_schema: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        input_schema,
    }
}

/// A tool failure: a fixed code, and the environments when the agent must ask.
#[derive(Debug, PartialEq)]
enum Failure {
    Invalid,
    NoEnvironments,
    Ambiguous(Vec<Value>),
    NotFound(Vec<Value>),
    Cloud(CloudError),
}

impl From<CloudError> for Failure {
    fn from(error: CloudError) -> Self {
        Self::Cloud(error)
    }
}

impl Failure {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid_arguments",
            Self::NoEnvironments => "no_environments",
            Self::Ambiguous(_) => "environment_ambiguous",
            Self::NotFound(_) => "environment_not_found",
            Self::Cloud(error) => error.code(),
        }
    }

    fn into_result(self) -> ToolResult {
        let mut content = json!({ "error": self.code() });
        if let Self::Ambiguous(environments) | Self::NotFound(environments) = self {
            content["environments"] = Value::Array(environments);
        }
        ToolResult {
            content,
            is_error: true,
        }
    }
}

/// `codex cloud exec`'s choice: the only environment, else an exact ID, else
/// one case-insensitive label. Anything else returns the list to ask from.
fn choose(environments: &[CloudEnvironment], requested: Option<&str>) -> Result<CloudEnvironment, Failure> {
    let Some(requested) = requested else {
        return match environments {
            [only] => Ok(only.clone()),
            _ => Err(Failure::Ambiguous(listing(environments))),
        };
    };
    if let Some(exact) = environments.iter().find(|env| env.id == requested) {
        return Ok(exact.clone());
    }
    let mut labelled = environments.iter().filter(|env| {
        env.label
            .as_deref()
            .is_some_and(|label| label.eq_ignore_ascii_case(requested))
    });
    match (labelled.next(), labelled.next()) {
        (Some(one), None) => Ok(one.clone()),
        (Some(_), Some(_)) => Err(Failure::Ambiguous(listing(environments))),
        (None, _) => Err(Failure::NotFound(listing(environments))),
    }
}

fn listing(environments: &[CloudEnvironment]) -> Vec<Value> {
    environments
        .iter()
        .map(|env| json!({ "id": env.id, "label": env.label, "pinned": env.pinned }))
        .collect()
}

fn label(environment: &CloudEnvironment) -> &str {
    environment.label.as_deref().unwrap_or(&environment.id)
}

fn row(task: &CloudTaskRow) -> Value {
    json!({ "task_id": task.id, "title": task.title, "status": task.status, "updated_at": task.updated_at,
        "environment": task.environment_label, "files_changed": task.diff.files_changed,
        "lines_added": task.diff.lines_added, "lines_removed": task.diff.lines_removed })
}

fn detail(task: &CloudTaskDetail) -> Value {
    json!({ "task_id": task.id, "title": task.title, "status": task.status, "attempt_status": task.attempt_status,
        "messages": task.messages, "files_changed": task.diff.files_changed, "lines_added": task.diff.lines_added,
        "lines_removed": task.diff.lines_removed, "url": task.url })
}

fn success(content: Value) -> ToolResult {
    ToolResult {
        content,
        is_error: false,
    }
}

/// The arguments object, refusing any key outside `allowed`.
fn fields<'a>(args: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>, Failure> {
    let object = args.as_object().ok_or(Failure::Invalid)?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(Failure::Invalid);
    }
    Ok(object)
}

/// An optional non-blank string of at most `chars` characters.
fn text<'a>(object: &'a Map<String, Value>, key: &str, chars: usize) -> Result<Option<&'a str>, Failure> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty() && text.chars().count() <= chars)
            .map(Some)
            .ok_or(Failure::Invalid),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
