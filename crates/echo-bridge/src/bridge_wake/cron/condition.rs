use super::{management::bad_arguments, timer_tool::refusal};
use crate::bridge_cloud::Cloud;
use echo_agent_api::ToolResult;
use echo_svc_cron::WakeId;
use futures_util::future::{AbortHandle, Abortable};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    future::Future,
    path::{Component, Path, PathBuf},
    pin::Pin,
    time::Duration,
};
use tokio::time::Instant;

const FILE_PERIOD: Duration = Duration::from_secs(1);
const CLOUD_PERIOD: Duration = Duration::from_secs(15);
const DIRECTORY: OFlags = OFlags::PATH
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Default)]
pub(super) struct Conditions {
    pub(super) home: Option<PathBuf>,
    pub(super) cloud: Option<Cloud>,
}

pub(super) struct Condition {
    probe: Probe,
    next: Instant,
    pending: Option<AbortHandle>,
}

enum Probe {
    File {
        target: FileTarget,
        change: Change,
        previous: Option<Stamp>,
    },
    Cloud {
        cloud: Cloud,
        task_id: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum Args {
    File { path: String, change: Change },
    CloudTask { task_id: String },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Created,
    Modified,
    Removed,
}

#[derive(Clone)]
struct FileTarget {
    home: PathBuf,
    relative: PathBuf,
    path: String,
}

struct Stamp(fs::Stat);

impl PartialEq for Stamp {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&self.0, &other.0);
        a.st_dev == b.st_dev
            && a.st_ino == b.st_ino
            && a.st_mtime == b.st_mtime
            && a.st_mtime_nsec == b.st_mtime_nsec
            && a.st_size == b.st_size
    }
}

pub(super) struct Reading(Result<Observation, Errno>);

enum Observation {
    File(Option<Stamp>),
    Cloud(Option<&'static str>),
}

pub(super) type Poll = Pin<Box<dyn Future<Output = Option<(WakeId, Reading)>> + Send>>;

impl Conditions {
    pub(super) fn arm(&self, value: Value) -> Result<Condition, ToolResult> {
        match value.get("source").and_then(Value::as_str) {
            Some("file" | "cloud_task") => {}
            Some(_) => return Err(unavailable()),
            None => return Err(bad_arguments()),
        }
        let probe = match serde_json::from_value(value).map_err(|_| bad_arguments())? {
            Args::File { path, change } => {
                let home = self.home.as_deref().ok_or_else(unavailable)?;
                let target = FileTarget::new(home, path)?;
                let previous = target.read().map_err(file_error)?;
                Probe::File {
                    target,
                    change,
                    previous,
                }
            }
            Args::CloudTask { task_id } => {
                if !Cloud::valid_task_id(&task_id) {
                    return Err(bad_arguments());
                }
                let cloud = self.cloud.clone().ok_or_else(unavailable)?;
                Probe::Cloud { cloud, task_id }
            }
        };
        Ok(Condition {
            next: Instant::now() + probe.period(),
            probe,
            pending: None,
        })
    }
}

impl Condition {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.is_none().then_some(self.next)
    }

    pub(super) fn start(&mut self, id: &WakeId, now: Instant) -> Option<Poll> {
        if self.deadline().is_none_or(|at| at > now) {
            return None;
        }
        let id = id.clone();
        let (abort, registration) = AbortHandle::new_pair();
        self.pending = Some(abort);
        self.next = now + self.probe.period();
        let read = self.probe.read();
        Some(Box::pin(async move {
            let result = Abortable::new(read, registration).await.ok()?;
            Some((id, Reading(result)))
        }))
    }

    pub(super) fn complete(&mut self, reading: Reading) -> Option<Value> {
        self.pending.take()?;
        match (&mut self.probe, reading.0.ok()?) {
            (
                Probe::File {
                    target,
                    change,
                    previous,
                },
                Observation::File(current),
            ) => {
                let fired = change.matches(previous.as_ref(), current.as_ref());
                *previous = current;
                fired.then(|| json!({"path":target.path,"change":change.name()}))
            }
            (Probe::Cloud { task_id, .. }, Observation::Cloud(Some(status @ ("ready" | "applied" | "error")))) => {
                Some(json!({"taskId":task_id,"status":status}))
            }
            _ => None,
        }
    }
}

impl Drop for Condition {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.abort();
        }
    }
}

impl Probe {
    fn period(&self) -> Duration {
        match self {
            Self::File { .. } => FILE_PERIOD,
            Self::Cloud { .. } => CLOUD_PERIOD,
        }
    }

    fn read(&self) -> Pin<Box<dyn Future<Output = Result<Observation, Errno>> + Send>> {
        match self {
            Self::File { target, .. } => {
                let target = target.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || target.read().map(Observation::File))
                        .await
                        .map_err(|_| Errno::IO)?
                })
            }
            Self::Cloud { cloud, task_id } => {
                let (cloud, task_id) = (cloud.clone(), task_id.clone());
                Box::pin(async move {
                    let status = tokio::time::timeout(CLOUD_PERIOD, cloud.task_status(&task_id))
                        .await
                        .ok()
                        .flatten();
                    Ok(Observation::Cloud(status))
                })
            }
        }
    }
}

impl Change {
    fn matches(self, before: Option<&Stamp>, after: Option<&Stamp>) -> bool {
        match self {
            Self::Created => before.is_none() && after.is_some(),
            Self::Modified => matches!((before, after), (Some(a), Some(b)) if a != b),
            Self::Removed => before.is_some() && after.is_none(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Modified => "modified",
            Self::Removed => "removed",
        }
    }
}

impl FileTarget {
    fn new(home: &Path, path: String) -> Result<Self, ToolResult> {
        let requested = Path::new(&path);
        if path.is_empty() || path.chars().any(char::is_control) {
            return Err(bad_arguments());
        }
        let relative = if requested.is_absolute() {
            requested.strip_prefix(home).map_err(|_| outside_roots())?.to_path_buf()
        } else {
            Path::new("workspace").join(requested)
        };
        let mut components = relative.components();
        if !matches!(components.next(), Some(Component::Normal(dir)) if dir == "workspace" || dir == "media")
            || components.clone().next().is_none()
            || !components.all(|part| matches!(part, Component::Normal(_)))
        {
            return Err(outside_roots());
        }
        Ok(Self {
            home: home.into(),
            relative,
            path,
        })
    }

    fn read(&self) -> Result<Option<Stamp>, Errno> {
        let Some(leaf) = self.relative.file_name() else {
            return Err(Errno::INVAL);
        };
        let mut dir = fs::open(&self.home, DIRECTORY, Mode::empty())?;
        for component in self.relative.iter().take(self.relative.components().count() - 1) {
            // Each ancestor is opened relative to its verified parent without
            // following symlinks, including when a directory was replaced.
            match fs::openat(&dir, component, DIRECTORY, Mode::empty()) {
                Ok(child) => dir = child,
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        match fs::statat(&dir, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => Ok(Some(Stamp(stat))),
            Ok(_) => Err(Errno::LOOP),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn file_error(error: Errno) -> ToolResult {
    match error {
        Errno::LOOP | Errno::NOTDIR => outside_roots(),
        _ => unavailable(),
    }
}

fn outside_roots() -> ToolResult {
    refusal(
        "outside_roots",
        "Use a regular file under the workspace or media directory without symlinks.",
    )
}

fn unavailable() -> ToolResult {
    refusal(
        "unavailable",
        "This condition cannot be checked here. Use a workspace or media file or an available Cloud task.",
    )
}
