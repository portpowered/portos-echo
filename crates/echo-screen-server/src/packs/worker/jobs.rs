//! Bounded serial installer admission and payload-free public status.
use super::super::{Error, download, view};
use crate::screen_http::{HttpState, authorized};
use axum::{
    Json,
    extract::{Request as HttpRequest, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub(crate) struct Request {
    pub(in crate::packs) id: String,
    pub(in crate::packs) digest: String,
    pub(in crate::packs) source: Source,
}

pub(in crate::packs) enum Source {
    Url(String),
    Gallery { id: String, url: reqwest::Url },
    Upload(axum::body::Bytes),
}

#[derive(Clone, Serialize)]
pub(crate) struct Job {
    id: String,
    status: &'static str,
    reason: Option<&'static str>,
    #[serde(skip)]
    gallery: Option<Receipt>,
}

#[derive(Clone, Serialize)]
pub(in crate::packs) struct Receipt {
    version: u8,
    status: &'static str,
    active: Option<String>,
    reason: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct Jobs {
    next: u64,
    entries: VecDeque<Job>,
}

impl Jobs {
    pub(in crate::packs) fn snapshot(&self) -> Vec<Job> {
        self.entries
            .iter()
            .filter(|job| job.gallery.is_none())
            .cloned()
            .collect()
    }

    pub(in crate::packs) fn admit(&mut self, gallery: bool) -> Option<String> {
        if self
            .entries
            .iter()
            .filter(|j| matches!(j.status, "queued" | "downloading"))
            .count()
            >= 4
        {
            return None;
        }
        let id = self.configured()?;
        if gallery {
            self.entries.back_mut()?.gallery = Some(Receipt {
                version: 1,
                status: "queued",
                active: None,
                reason: None,
            });
        }
        Some(id)
    }

    pub(in crate::packs) fn configured(&mut self) -> Option<String> {
        self.next = self.next.checked_add(1)?;
        if self.entries.len() == 32 {
            let index = self
                .entries
                .iter()
                .position(|j| matches!(j.status, "installed" | "failed"))?;
            self.entries.remove(index);
        }
        let id = self.next.to_string();
        self.entries.push_back(Job {
            id: id.clone(),
            status: "queued",
            reason: None,
            gallery: None,
        });
        Some(id)
    }

    pub(in crate::packs) fn update(&mut self, id: &str, status: &'static str, error: Option<Error>) {
        if let Some(job) = self.entries.iter_mut().find(|job| job.id == id) {
            job.status = status;
            job.reason = error.map(reason);
            if let Some(receipt) = &mut job.gallery {
                receipt.status = status;
            }
        }
    }

    pub(in crate::packs) fn finish_gallery(&mut self, id: &str, result: Result<String, &'static str>) {
        if let Some(job) = self.entries.iter_mut().find(|job| job.id == id)
            && let Some(receipt) = &mut job.gallery
        {
            match result {
                Ok(active) => {
                    job.status = "installed";
                    receipt.status = "applied";
                    receipt.active = Some(active);
                }
                Err(reason) => {
                    job.status = "failed";
                    receipt.status = "failed";
                    receipt.reason = Some(reason);
                }
            }
        }
    }

    pub(in crate::packs) fn receipt(&self, id: &str) -> Option<Receipt> {
        self.entries.iter().find(|job| job.id == id)?.gallery.clone()
    }
}

fn reason(error: Error) -> &'static str {
    match error {
        Error::Ca => "tls_failed",
        Error::Url => "invalid_url",
        Error::Download => "download_failed",
        Error::Deadline => "download_timeout",
        Error::Digest => "checksum_mismatch",
        Error::Path => "unsafe_path",
        Error::Link => "link_entry",
        Error::Entry => "special_entry",
        Error::Duplicate => "duplicate_entry",
        Error::Count => "file_count_limit",
        Error::Size | Error::Transfer => "expanded_size_limit",
        Error::Clip => "clip_size_limit",
        Error::Model => "model_size_limit",
        Error::Manifest | Error::Reference | Error::Type | Error::Archive => "invalid_manifest",
        Error::Css => "unsafe_css",
        Error::Script => "untrusted_script",
        Error::Storage | Error::Conflict | Error::Cancelled => "install_failed",
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    version: u8,
    url: String,
    sha256: String,
}

fn validate(input: &Input) -> Result<(), &'static str> {
    if download::url(&input.url).is_err() {
        return Err("invalid_url");
    }
    if !digest(&input.sha256) {
        return Err("invalid_sha256");
    }
    Ok(())
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn refused(reason: &'static str) -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(serde_json::json!({"version":1,"reason":reason})),
    )
        .into_response()
}

pub(crate) async fn install(State(state): State<HttpState>, request: HttpRequest) -> Response {
    if let Err(status) = view::guard(&state, request.uri(), request.headers()).await {
        return status.into_response();
    }
    let uri = request.uri().clone();
    let input: Input = match view::input(&state, request).await {
        Ok(input) => input,
        Err(status) => return status.into_response(),
    };
    if input.version != 1 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if let Err(reason) = validate(&input) {
        return refused(reason);
    }
    admit(&state, &uri, Source::Url(input.url), input.sha256)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

/// `POST /screen-packs/v1/archive?token=…&sha256=…`, the archive itself in
/// the body: echo-setup installs the packs its release bundle carries this
/// way, over its adb forward, so they need no published release or network.
/// The archive takes the same checks as a download, as one more job.
pub(crate) async fn upload(State(state): State<HttpState>, request: HttpRequest) -> Response {
    if let Err(status) = view::guard(&state, request.uri(), request.headers()).await {
        return status.into_response();
    }
    let uri = request.uri().clone();
    let gzip = request
        .headers()
        .get("content-type")
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"application/gzip"));
    if !gzip {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(axum::extract::Query(query)) = axum::extract::Query::<Vec<(String, String)>>::try_from_uri(&uri) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mut digests = query
        .into_iter()
        .filter(|(name, _)| name == "sha256")
        .map(|(_, value)| value);
    let (Some(sha256), None) = (digests.next(), digests.next()) else {
        return refused("invalid_sha256");
    };
    if !digest(&sha256) {
        return refused("invalid_sha256");
    }
    let limit = usize::try_from(super::super::TRANSFER_LIMIT).unwrap_or(usize::MAX);
    let body = tokio::select! {
        biased;
        () = crate::cancelled(state.stop.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        () = crate::draining(state.drain.clone()) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        result = axum::body::to_bytes(request.into_body(), limit) => result,
    };
    let Ok(body) = body else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    admit(&state, &uri, Source::Upload(body), sha256.to_ascii_lowercase())
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

// Serialize queue admission with revocation and drain, as at commit.
pub(in crate::packs) async fn admit(
    state: &HttpState,
    uri: &axum::http::Uri,
    source: Source,
    digest: String,
) -> Result<Response, StatusCode> {
    let sender = state.packs.requests.get().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    let permit = sender.try_reserve().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let core = state.core.lock().await;
    if !authorized(&core, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut jobs = state.packs.jobs.lock().await;
    if !core.accepting() || *state.stop.borrow() || state.drain.borrow().is_some() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    let id = jobs
        .admit(matches!(source, Source::Gallery { .. }))
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    permit.send(Request {
        id: id.clone(),
        digest,
        source,
    });
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({"version":1,"job":id}))).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_bound_pending_and_history_without_evicting_live_work() {
        let mut jobs = Jobs::default();
        let first = jobs.admit(false).unwrap();
        jobs.update(&first, "downloading", None);
        for _ in 0..3 {
            assert!(jobs.admit(true).is_some());
        }
        assert_eq!(jobs.admit(false), None);
        for _ in 0..40 {
            let id = jobs.configured().unwrap();
            jobs.update(&id, "failed", Some(Error::Digest));
        }
        assert_eq!(jobs.snapshot().len(), 29);
        assert_eq!(jobs.snapshot()[0].id, first);
        assert_eq!(jobs.snapshot()[0].status, "downloading");
        assert_eq!(jobs.snapshot()[28].reason, Some("checksum_mismatch"));
        jobs.update(&first, "installed", None);
        assert!(jobs.admit(false).is_some());
        assert_eq!(jobs.admit(false), None);
    }
}
