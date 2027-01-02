use super::{Command, INDEX, METADATA_LIMIT, Release, SOCKET, Status, unsupported};
use crate::packs::gallery::{Fault, fetch::Transport};
use reqwest::Url;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::{Mutex, OnceCell},
    time::timeout,
};

type Result<T> = std::result::Result<T, &'static str>;
const INDEX_FILE: &str = "echo-update.json";
const BUSY: [&str; 4] = ["checking", "downloading", "verifying", "installing"];

struct State {
    status: Status,
    offer: Option<Release>,
}

// One physical installer, including across loopback listener rebinds.
static STATE: Mutex<Option<State>> = Mutex::const_new(None);

pub(super) async fn exchange(command: Command) -> Status {
    let mut state = STATE.lock().await;
    if state
        .as_ref()
        .is_none_or(|s| matches!(s.status.phase.as_str(), "restarting" | "unsupported"))
    {
        let Ok(Ok((_, status))) = timeout(Duration::from_secs(3), connect()).await else {
            return state.as_ref().map_or_else(unsupported, |s| s.status.clone());
        };
        *state = Some(State { status, offer: None });
    }
    let Some(state) = state.as_mut() else {
        return unsupported();
    };
    let Some(installed) = state.status.installed.clone() else {
        return unsupported();
    };
    if command == Command::Status
        || BUSY.contains(&state.status.phase.as_str())
        || matches!(state.status.phase.as_str(), "restarting" | "unsupported")
    {
        return state.status.clone();
    }
    let offer = match command {
        Command::Check => None,
        Command::Install { version } => match state.offer.take().filter(|r| r.version == version) {
            Some(confirmed) => Some(confirmed),
            None => return failure(&state.status, "version_changed"),
        },
        Command::Status => return state.status.clone(),
    };
    state.status.phase = if offer.is_none() { "checking" } else { "downloading" }.into();
    state.status.error = None;
    state.offer = None;
    if offer.is_none() {
        state.status.available = None;
        state.status.bytes = None;
    }
    tokio::spawn(run(installed, offer));
    state.status.clone()
}

fn failure(status: &Status, error: &str) -> Status {
    Status {
        phase: "failed".into(),
        error: Some(error.into()),
        available: None,
        bytes: None,
        installed: status.installed.clone(),
    }
}

async fn run(installed: String, offer: Option<Release>) {
    let outcome = timeout(Duration::from_mins(20), job(&installed, offer.as_ref()))
        .await
        .unwrap_or(Err("timeout"));
    let mut guard = STATE.lock().await;
    let Some(state) = guard.as_mut() else { return };
    match outcome {
        Err(reason) => state.status = failure(&state.status, reason),
        Ok(Some(release)) => {
            state.status.phase = "available".into();
            state.status.available = Some(release.version.clone());
            state.status.bytes = Some(release.bytes);
            state.offer = Some(release);
        }
        Ok(None) => state.status.phase = if offer.is_none() { "current" } else { "restarting" }.into(),
    }
}

async fn phase(label: &str) {
    if let Some(state) = STATE.lock().await.as_mut() {
        state.status.phase = label.into();
    }
}

async fn connect() -> Result<(UnixStream, Status)> {
    let mut socket = UnixStream::connect(SOCKET).await.map_err(|_| "unsupported")?;
    if socket.peer_cred().map_err(|_| "unauthorized")?.uid() != 0 {
        return Err("unauthorized");
    }
    let size = socket.read_u16().await.map_err(|_| "unavailable")?;
    if size > 1024 {
        return Err("unavailable");
    }
    let mut bytes = vec![0; usize::from(size)];
    socket.read_exact(&mut bytes).await.map_err(|_| "unavailable")?;
    let status: Status = serde_json::from_slice(&bytes).map_err(|_| "unavailable")?;
    Ok((socket, status))
}

fn network(error: Fault) -> &'static str {
    match error {
        Fault::Offline => "offline",
        Fault::Missing => "unavailable",
        Fault::Invalid => "download",
    }
}

async fn check(client: &Transport) -> Result<(Release, Vec<u8>)> {
    let url = Url::parse(INDEX).map_err(|_| "unavailable")?;
    let (tag, bytes) = client.get(url, INDEX_FILE, METADATA_LIMIT).await.map_err(network)?;
    let release = Release::verified(&bytes)?;
    if tag.as_deref().is_some_and(|s| s != release.version) {
        return Err("version_changed");
    }
    Ok((release, bytes))
}

async fn job(installed: &str, offer: Option<&Release>) -> Result<Option<Release>> {
    let client = Transport {
        ca: Some(PathBuf::from("/data/local/echo/bin/cacert.pem")),
        peer: None,
        client: OnceCell::new(),
    };
    let (release, bytes) = timeout(Duration::from_secs(25), check(&client))
        .await
        .map_err(|_| "timeout")??;
    let newer = release.newer_than(installed)?;
    let Some(confirmed) = offer else {
        return Ok(newer.then_some(release));
    };
    if confirmed != &release || !newer {
        return Err("version_changed");
    }
    let file = format!("echo-{}-armv7.tar.gz", release.version);
    let url = format!(
        "https://github.com/portpowered/portos-echo/releases/download/v{}/{file}",
        release.version
    );
    let url = Url::parse(&url).map_err(|_| "download")?;
    let (_, response) = timeout(Duration::from_secs(30), client.response(url, &file))
        .await
        .map_err(|_| "timeout")?
        .map_err(network)?;
    let (mut socket, status) = connect().await?;
    if status.installed.as_deref() != Some(installed) {
        return Err("version_changed");
    }
    let size = u16::try_from(bytes.len()).map_err(|_| "signature")?;
    socket.write_u16(size).await.map_err(|_| "unavailable")?;
    socket.write_all(&bytes).await.map_err(|_| "unavailable")?;
    ack(&mut socket).await?;
    download(response, &mut socket, &release).await?;
    phase("verifying").await;
    socket.write_u8(1).await.map_err(|_| "install")?;
    socket.shutdown().await.map_err(|_| "install")?;
    ack(&mut socket).await?;
    phase("installing").await;
    ack(&mut socket).await?;
    Ok(None)
}

async fn ack(socket: &mut UnixStream) -> Result<()> {
    let size = socket.read_u8().await.map_err(|_| "install")?;
    if size == 0 {
        return Ok(());
    }
    let mut code = vec![0; usize::from(size)];
    socket.read_exact(&mut code).await.map_err(|_| "install")?;
    Err([
        "busy",
        "checksum",
        "signature",
        "no_space",
        "restart",
        "incompatible",
        "version_changed",
    ]
    .into_iter()
    .find(|item| item.as_bytes() == code)
    .unwrap_or("install"))
}

async fn download(mut response: reqwest::Response, socket: &mut UnixStream, release: &Release) -> Result<()> {
    if response.content_length().is_some_and(|size| size != release.bytes) {
        return Err("checksum");
    }
    let mut left = release.bytes;
    let mut hash = Sha256::new();
    while let Some(chunk) = timeout(Duration::from_secs(30), response.chunk())
        .await
        .map_err(|_| "timeout")?
        .map_err(|_| "download")?
    {
        left = left.checked_sub(chunk.len() as u64).ok_or("checksum")?;
        hash.update(&chunk);
        socket.write_all(&chunk).await.map_err(|_| "download")?;
    }
    if left != 0 || hex::encode(hash.finalize()) != release.sha256 {
        return Err("checksum");
    }
    Ok(())
}
