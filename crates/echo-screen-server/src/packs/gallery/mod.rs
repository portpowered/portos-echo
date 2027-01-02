//! Paired projection of the latest release, with same-origin preview delivery.
pub(crate) mod fetch;
mod index;
mod install;
pub(crate) use install::{install, receipt};

use crate::screen_http::HttpState;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::json;
use std::{future::Future, net::SocketAddr, path::PathBuf, time::Duration};
use tokio::sync::{Mutex, OnceCell, Semaphore};

const INDEX_LIMIT: usize = 64 * 1024;
const PREVIEW_LIMIT: usize = 4 * 1024 * 1024;
const MAX_REVISION: u64 = 9_007_199_254_740_991;
const DEADLINE: Duration = Duration::from_secs(5);

pub(crate) struct Gallery {
    transport: fetch::Transport,
    refresh: Mutex<()>,
    snapshot: Mutex<Option<Snapshot>>,
    previews: Semaphore,
}

struct Snapshot {
    revision: u64,
    release: index::Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Missing,
    Offline,
    Invalid,
}

impl Gallery {
    pub fn new(ca: Option<PathBuf>, peer: Option<SocketAddr>) -> Self {
        Self {
            transport: fetch::Transport {
                ca,
                peer,
                client: OnceCell::new(),
            },
            refresh: Mutex::new(()),
            snapshot: Mutex::default(),
            previews: Semaphore::new(8),
        }
    }

    async fn read_index(&self) -> Result<index::Release, Fault> {
        let url = Url::parse(fetch::LATEST).map_err(|_| Fault::Invalid)?;
        let (tag, bytes) = self.transport.get(url, "screenpacks.json", INDEX_LIMIT).await?;
        index::Release::parse(&bytes, tag.as_deref())
    }

    async fn read_preview(&self, url: Url) -> Result<Vec<u8>, Fault> {
        let file = url.path().rsplit('/').next().ok_or(Fault::Invalid)?.to_owned();
        let (_, bytes) = self.transport.get(url, &file, PREVIEW_LIMIT).await?;
        if !png(&bytes) {
            return Err(Fault::Invalid);
        }
        Ok(bytes)
    }

    pub(super) async fn download(
        &self,
        url: Url,
        destination: &std::path::Path,
        progress: &tokio::sync::Notify,
    ) -> Result<(), super::Error> {
        self.transport.archive(url, destination, progress).await
    }
}

pub(crate) async fn catalog(State(state): State<HttpState>, uri: Uri, headers: HeaderMap) -> Response {
    let result = async {
        let gallery = guard(&state, &uri, &headers).await?;
        let _refresh = gallery
            .refresh
            .try_lock()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let release = bounded(&state, gallery.read_index()).await?;
        guard(&state, &uri, &headers).await?;
        let release = match release {
            Ok(release) => release,
            Err(Fault::Missing) => return Ok(StatusCode::NOT_FOUND.into_response()),
            Err(fault) => {
                let reason = if fault == Fault::Offline {
                    "offline"
                } else {
                    "index_unavailable"
                };
                return Ok((StatusCode::BAD_GATEWAY, Json(json!({"version":1,"reason":reason}))).into_response());
            }
        };
        let mut snapshot = gallery.snapshot.lock().await;
        if snapshot.as_ref().is_none_or(|prior| prior.release != release) {
            let revision = snapshot.as_ref().map_or(1, |prior| prior.revision + 1);
            if revision > MAX_REVISION {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            *snapshot = Some(Snapshot { revision, release });
        }
        let snapshot = snapshot.as_ref().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        Ok(Json(json!({"version":1,"revision":snapshot.revision,"packs":snapshot.release.cards()})).into_response())
    }
    .await;
    result.unwrap_or_else(IntoResponse::into_response)
}

#[derive(Deserialize)]
struct PreviewQuery {
    revision: u64,
}

pub(crate) async fn preview(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let result: Result<Response, StatusCode> = async {
        let gallery = guard(&state, &uri, &headers).await?;
        let Query(query) = Query::<PreviewQuery>::try_from_uri(&uri).map_err(|_| StatusCode::BAD_REQUEST)?;
        validate(query.revision, &id)?;
        let _permit = gallery
            .previews
            .try_acquire()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let url = preview_url(gallery, query.revision, &id).await?;
        let bytes = bounded(&state, gallery.read_preview(url)).await?;
        guard(&state, &uri, &headers).await?;
        preview_url(gallery, query.revision, &id).await?;
        let bytes = bytes.map_err(|_| StatusCode::NOT_FOUND)?;
        Ok((
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            bytes,
        )
            .into_response())
    }
    .await;
    result.unwrap_or_else(IntoResponse::into_response)
}

fn validate(revision: u64, id: &str) -> Result<(), StatusCode> {
    let (name, version) = id.split_once('@').ok_or(StatusCode::BAD_REQUEST)?;
    if !(1..=MAX_REVISION).contains(&revision) || !super::manifest::name(name) || !super::manifest::version(version) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(())
}

async fn guard<'a>(state: &'a HttpState, uri: &Uri, headers: &HeaderMap) -> Result<&'a Gallery, StatusCode> {
    super::view::guard(state, uri, headers).await?;
    if headers.get_all(header::ORIGIN).iter().nth(1).is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    state.packs.gallery.get().ok_or(StatusCode::SERVICE_UNAVAILABLE)
}

async fn preview_url(gallery: &Gallery, revision: u64, id: &str) -> Result<Url, StatusCode> {
    let snapshot = gallery.snapshot.lock().await;
    let snapshot = snapshot
        .as_ref()
        .filter(|value| value.revision == revision)
        .ok_or(StatusCode::CONFLICT)?;
    snapshot.release.preview(id).ok_or(StatusCode::NOT_FOUND)
}

async fn bounded<T>(
    state: &HttpState,
    request: impl Future<Output = Result<T, Fault>>,
) -> Result<Result<T, Fault>, StatusCode> {
    tokio::select! {
        biased;
        () = crate::cancelled(state.stop.clone()) => Err(StatusCode::SERVICE_UNAVAILABLE),
        () = crate::draining(state.drain.clone()) => Err(StatusCode::SERVICE_UNAVAILABLE),
        result = time_limit(request) => Ok(result),
    }
}

async fn time_limit<T>(request: impl Future<Output = Result<T, Fault>>) -> Result<T, Fault> {
    tokio::time::timeout(DEADLINE, request)
        .await
        .map_err(|_| Fault::Offline)?
}

fn png(bytes: &[u8]) -> bool {
    fn bounded_dimension(bytes: &[u8]) -> bool {
        <[u8; 4]>::try_from(bytes).is_ok_and(|value| (1..=2048).contains(&u32::from_be_bytes(value)))
    }
    bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        && bytes.get(16..20).is_some_and(bounded_dimension)
        && bytes.get(20..24).is_some_and(bounded_dimension)
        && bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn stalled_release_fetch_has_an_offline_deadline() {
        let started = tokio::time::Instant::now();
        assert_eq!(
            time_limit(std::future::pending::<Result<(), Fault>>()).await,
            Err(Fault::Offline)
        );
        assert_eq!(started.elapsed(), DEADLINE);
    }
}
