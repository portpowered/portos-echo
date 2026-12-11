use super::presence::Motion;
use super::{management::bad_arguments, timer_tool::refusal};
use crate::{bridge_cloud::Cloud, bridge_operator::codex_host::exec_capability};
use echo_agent_api::ToolResult;
use echo_codex_embed::{ExecMetadata, FileMetadata};
use echo_config::{BridgeConfig, CodexExec};
use echo_svc_cron::{
    FileChange, WakeId, WatchSpec,
    presence::{Facts, PresenceState},
};
use futures_util::future::{AbortHandle, Abortable};
use rustix::{
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    future::Future,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    pin::Pin,
    time::Duration,
};
use tokio::{sync::OnceCell, time::Instant};

const FILE_PERIOD: Duration = Duration::from_secs(1);
const EXEC_READ_TIMEOUT: Duration = Duration::from_secs(5);
const CLOUD_PERIOD: Duration = Duration::from_secs(15);
const DIRECTORY: OFlags = OFlags::PATH
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Default)]
pub(super) struct Conditions {
    pub(super) home: Option<PathBuf>,
    pub(super) cloud: Option<Cloud>,
    pub(super) workspace: Option<ExecWorkspace>,
}

pub(super) struct ExecWorkspace {
    config: CodexExec,
    client: OnceCell<ExecMetadata>,
}

impl ExecWorkspace {
    async fn client(&self) -> Result<&ExecMetadata, ToolResult> {
        self.client
            .get_or_try_init(|| async {
                let capability = exec_capability(&self.config).map_err(|_| unavailable())?;
                ExecMetadata::new(capability).map_err(|_| unavailable())
            })
            .await
    }
}

pub(super) struct Condition {
    probe: Probe,
    next: Instant,
    pending: Option<AbortHandle>,
}

enum Probe {
    File {
        target: FileTarget,
        change: FileChange,
        previous: Option<Stamp>,
    },
    Cloud {
        cloud: Cloud,
        task_id: String,
    },
    Presence {
        state: PresenceState,
        min_absent: Duration,
        armed_at: Instant,
    },
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
enum Args {
    File {
        path: String,
        change: FileChange,
    },
    CloudTask {
        task_id: String,
    },
    Portos(PortosArgs),
    Presence {
        state: PresenceState,
        #[serde(default, deserialize_with = "super::timer_tool::present")]
        min_absent_seconds: Option<u64>,
    },
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum PortosArgs {
    Attribute {
        #[serde(rename = "route")]
        _route: String,
        #[serde(rename = "attribute")]
        _attribute: String,
        #[serde(rename = "equals")]
        _equals: Option<Value>,
    },
    Event {
        #[serde(rename = "route")]
        _route: String,
        #[serde(rename = "event")]
        _event: String,
    },
}

#[derive(Clone)]
struct FileTarget {
    home: PathBuf,
    relative: PathBuf,
    path: String,
    exec: Option<ExecMetadata>,
}

enum Stamp {
    Local(fs::Stat),
    Exec(FileMetadata),
}

impl PartialEq for Stamp {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Local(a), Self::Local(b)) => {
                a.st_dev == b.st_dev
                    && a.st_ino == b.st_ino
                    && a.st_mtime == b.st_mtime
                    && a.st_mtime_nsec == b.st_mtime_nsec
                    && a.st_size == b.st_size
            }
            // Exec timestamps have millisecond precision. An in-place, same-size rewrite
            // with both mtimes in the same millisecond can leave the stamp unchanged.
            (Self::Exec(a), Self::Exec(b)) => a == b,
            _ => false,
        }
    }
}

pub(super) struct Reading(Result<Observation, Errno>);

enum Observation {
    File(Option<Stamp>),
    Cloud(Option<&'static str>),
}

pub(super) type Poll = Pin<Box<dyn Future<Output = Option<(WakeId, Reading)>> + Send>>;

impl Conditions {
    pub(super) fn configured(config: &BridgeConfig, cloud: Option<Cloud>) -> Self {
        let home = config.home.as_ref().map(|home| home.dir.clone());
        let workspace = home.as_ref().and_then(|home| {
            let exec = config.codex.exec.as_ref()?;
            (exec.workspace == home.join("workspace")).then(|| ExecWorkspace {
                config: exec.clone(),
                client: OnceCell::new(),
            })
        });
        Self { home, cloud, workspace }
    }

    pub(super) async fn arm(&self, value: Value, camera: bool) -> Result<Condition, ToolResult> {
        let probe = match serde_json::from_value(value).map_err(|_| bad_arguments())? {
            Args::File { path, change } => {
                let home = self.home.as_deref().ok_or_else(unavailable)?;
                let mut target = FileTarget::new(home, path)?;
                if target.relative.starts_with("workspace")
                    && let Some(workspace) = &self.workspace
                {
                    // Boot can start the core before the exec launcher creates the capability.
                    target.exec = Some(workspace.client().await?.clone());
                }
                let previous = target.clone().read().await.map_err(file_error)?;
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
            Args::Presence {
                state: PresenceState::Looking | PresenceState::Present,
                ..
            } => {
                return Err(refusal(
                    "unavailable",
                    "The camera can check arrived and left with motion detection.",
                ));
            }
            Args::Presence {
                state,
                min_absent_seconds,
            } if camera => Probe::Presence {
                state,
                min_absent: Duration::from_secs(min_absent_seconds.unwrap_or(30)),
                armed_at: Instant::now(),
            },
            Args::Portos(PortosArgs::Attribute { .. } | PortosArgs::Event { .. }) | Args::Presence { .. } => {
                return Err(unavailable());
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
    pub(super) fn spec(&self) -> WatchSpec {
        match &self.probe {
            Probe::File { target, change, .. } => WatchSpec::File {
                path: PathBuf::from(&target.path),
                on: *change,
            },
            Probe::Cloud { task_id, .. } => WatchSpec::CloudTask {
                task_id: task_id.clone(),
            },
            Probe::Presence { state, min_absent, .. } => WatchSpec::Presence {
                state: *state,
                min_absent: *min_absent,
            },
        }
    }

    pub(super) fn source(&self) -> &'static str {
        match self.probe {
            Probe::File { .. } => "file",
            Probe::Cloud { .. } => "cloud_task",
            Probe::Presence { .. } => "presence",
        }
    }

    pub(super) fn presence(&self) -> bool {
        matches!(self.probe, Probe::Presence { .. })
    }

    pub(super) fn presence_facts(&self, motion: &Motion) -> Option<Facts> {
        let Probe::Presence {
            state,
            min_absent,
            armed_at,
        } = self.probe
        else {
            return None;
        };
        motion.check(state, armed_at, min_absent)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        (!self.presence() && self.pending.is_none()).then_some(self.next)
    }

    pub(super) fn start(&mut self, id: &WakeId, now: Instant) -> Option<Poll> {
        if self.deadline().is_none_or(|at| at > now) {
            return None;
        }
        let id = id.clone();
        let (abort, registration) = AbortHandle::new_pair();
        self.pending = Some(abort);
        self.next = now + self.probe.period();
        let read = self.probe.read()?;
        Some(Box::pin(async move {
            let result = Abortable::new(read, registration).await.ok()?;
            Some((id, Reading(result)))
        }))
    }

    pub(super) fn complete(&mut self, reading: Reading, watch: bool) -> Option<Value> {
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
                let fired = changed(*change, previous.as_ref(), current.as_ref());
                *previous = current;
                fired.then(|| json!({"path":target.path,"change":change_name(*change)}))
            }
            (Probe::Cloud { task_id, .. }, Observation::Cloud(Some(status)))
                if matches!(status, "ready" | "applied" | "error") || (watch && status == "completed") =>
            {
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
            Self::Presence { .. } => Duration::ZERO,
        }
    }

    fn read(&self) -> Option<Pin<Box<dyn Future<Output = Result<Observation, Errno>> + Send>>> {
        let read: Pin<Box<dyn Future<Output = Result<Observation, Errno>> + Send>> = match self {
            Self::File { target, .. } => {
                let target = target.clone();
                Box::pin(async move { target.read().await.map(Observation::File) })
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
            Self::Presence { .. } => return None,
        };
        Some(read)
    }
}

fn changed(change: FileChange, before: Option<&Stamp>, after: Option<&Stamp>) -> bool {
    match change {
        FileChange::Created => before.is_none() && after.is_some(),
        FileChange::Modified => matches!((before, after), (Some(a), Some(b)) if a != b),
        FileChange::Removed => before.is_some() && after.is_none(),
    }
}

fn change_name(change: FileChange) -> &'static str {
    match change {
        FileChange::Created => "created",
        FileChange::Modified => "modified",
        FileChange::Removed => "removed",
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
            exec: None,
        })
    }

    async fn read(self) -> Result<Option<Stamp>, Errno> {
        if let Some(exec) = &self.exec {
            let path = self.home.join(&self.relative);
            return tokio::time::timeout(EXEC_READ_TIMEOUT, Self::read_exec(exec, &path, &self.home))
                .await
                .map_err(|_| Errno::TIMEDOUT)?;
        }
        tokio::task::spawn_blocking(move || self.read_local())
            .await
            .map_err(|_| Errno::IO)?
    }

    async fn read_exec(exec: &ExecMetadata, path: &Path, home: &Path) -> Result<Option<Stamp>, Errno> {
        match Self::exec_metadata(exec, path).await {
            Ok(metadata) if metadata.is_file && !metadata.is_symlink => Ok(Some(Stamp::Exec(metadata))),
            Ok(_) => Err(Errno::LOOP),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == ErrorKind::InvalidInput => Err(Errno::LOOP),
            Err(error) => {
                if error.kind() == ErrorKind::Other {
                    // The exec server reports a blocked directory traversal as an internal
                    // error. Stat the prefixes without following links to classify it.
                    for ancestor in path.ancestors().skip(1).take_while(|ancestor| *ancestor != home) {
                        match Self::exec_metadata(exec, ancestor).await {
                            Ok(metadata) if !metadata.is_directory || metadata.is_symlink => return Err(Errno::NOTDIR),
                            Err(error) if error.kind() == ErrorKind::InvalidInput => return Err(Errno::LOOP),
                            _ => (),
                        }
                    }
                }
                Err(Errno::IO)
            }
        }
    }

    async fn exec_metadata(exec: &ExecMetadata, path: &Path) -> std::io::Result<FileMetadata> {
        let uri = reqwest::Url::from_file_path(path).map_err(|()| std::io::Error::from(ErrorKind::InvalidInput))?;
        exec.read(uri.as_str()).await
    }

    fn read_local(&self) -> Result<Option<Stamp>, Errno> {
        let Some((parent, leaf)) = self.relative.parent().zip(self.relative.file_name()) else {
            return Err(Errno::INVAL);
        };
        let mut dir = fs::open(&self.home, DIRECTORY, Mode::empty())?;
        for component in parent {
            // Each ancestor is opened relative to its verified parent without
            // following symlinks, including when a directory was replaced.
            match fs::openat(&dir, component, DIRECTORY, Mode::empty()) {
                Ok(child) => dir = child,
                Err(Errno::NOENT) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        match fs::statat(&dir, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) if FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile => Ok(Some(Stamp::Local(stat))),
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
