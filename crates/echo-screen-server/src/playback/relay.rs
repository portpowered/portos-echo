//! Same-origin, read-only relay. No client-supplied addresses, credentials,
//! cookies, referer or redirect forwarding. Resource names die with the track.
#[cfg(test)]
mod tests;

use super::{
    nonce,
    playlist::{self, Asset, Children},
    uri,
};
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::stream;
use reqwest::{Client, Url};
use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{OnceCell, OwnedSemaphorePermit, Semaphore, watch},
    time::timeout,
};

type Result<T> = std::result::Result<T, StatusCode>;
const INVALID: StatusCode = StatusCode::BAD_GATEWAY;
const IDLE: Duration = Duration::from_secs(15);

pub(super) struct Source {
    pub id: String,
    root: Asset,
    children: Mutex<Children>,
    client: OnceCell<Client>,
    slots: Arc<Semaphore>,
    cancelled: watch::Sender<bool>,
}

impl Source {
    pub fn new(url: Url) -> Self {
        Self {
            id: nonce(),
            root: Asset::root(url),
            children: Mutex::default(),
            client: OnceCell::new(),
            slots: Arc::new(Semaphore::new(6)),
            cancelled: watch::channel(false).0,
        }
    }

    pub fn path(&self) -> String {
        format!("/_screen/playback/{}/{}", self.id, self.root.name)
    }

    pub fn cancel(&self) {
        self.cancelled.send_replace(true);
    }

    fn asset(&self, file: &str) -> Result<Asset> {
        if self.root.name == file {
            return Ok(self.root.clone());
        }
        self.children
            .lock()
            .map_err(|_| INVALID)?
            .get(file)
            .ok_or(StatusCode::NOT_FOUND)
    }
}

async fn client() -> Result<Client> {
    #[cfg(target_os = "android")]
    let builder = crate::packs::download::trusted_builder(std::path::Path::new("/data/local/echo/bin/cacert.pem"))
        .await
        .ok_or(INVALID)?;
    #[cfg(not(target_os = "android"))]
    let builder = crate::packs::download::client_builder();
    builder
        .dns_resolver(Arc::new(uri::PublicDns))
        .connect_timeout(Duration::from_secs(4))
        .read_timeout(IDLE)
        .referer(false)
        .pool_max_idle_per_host(2)
        .build()
        .map_err(|_| INVALID)
}

pub(super) async fn serve(source: Arc<Source>, file: &str, query: &str, range: Option<&str>) -> Result<Response> {
    let permit = source
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let mut asset = source.asset(file)?;
    if range.is_some_and(|value| !valid_range(value)) {
        return Err(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    tokio::select! {
        biased;
        () = crate::cancelled(source.cancelled.subscribe()) => Err(StatusCode::GONE),
        request = timeout(IDLE, async {
            let client = source.client.get_or_try_init(client).await?;
            let upstream = fetch(client, &mut asset, range).await?;
            let mime = upstream.headers().get(header::CONTENT_TYPE).and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next()).unwrap_or("").trim().to_ascii_lowercase();
            if asset.playlist || playlist::hls(&asset.url) || mime.contains("mpegurl") {
                if !asset.playlist && asset.depth != 0 { return Err(INVALID); }
                return manifest(upstream, &source, &asset, query).await;
            }
            let start = response_start(&upstream,range).ok_or(INVALID)?;
            audio(upstream, &mime, &asset, start, source.cancelled.subscribe(), permit).await
        }) => request.map_err(|_|StatusCode::GATEWAY_TIMEOUT)?,
    }
}

fn valid_range(value: &str) -> bool {
    value
        .strip_prefix("bytes=")
        .and_then(|value| value.split_once('-'))
        .is_some_and(|(start, end)| {
            if start.is_empty() {
                return decimal(end).is_some_and(|n| n > 0);
            }
            decimal(start).is_some_and(|first| end.is_empty() || decimal(end).is_some_and(|last| first <= last))
        })
}

fn decimal(part: &str) -> Option<u64> {
    part.bytes()
        .all(|c| c.is_ascii_digit())
        .then(|| part.parse().ok())
        .flatten()
}

// A forged Content-Range must not turn the start of an untrusted response
// into arbitrary "seek bytes" that skip media type validation.
fn response_start(response: &reqwest::Response, requested: Option<&str>) -> Option<u64> {
    let range = response.headers().get(header::CONTENT_RANGE);
    if response.status() == StatusCode::OK {
        return range.is_none().then_some(0);
    }
    let (requested, end) = requested?.strip_prefix("bytes=")?.split_once('-')?;
    let (interval, total) = range?.to_str().ok()?.strip_prefix("bytes ")?.split_once('/')?;
    let (start, last) = interval.split_once('-')?;
    let (first, last) = (decimal(start)?, decimal(last)?);
    let length = last.checked_sub(first)?.checked_add(1)?;
    if response.content_length().is_some_and(|len| len != length) || (total != "*" && decimal(total)? <= last) {
        return None;
    }
    if requested.is_empty() {
        return (first == decimal(total)?.saturating_sub(decimal(end)?)).then_some(first);
    }
    (first == decimal(requested)? && (end.is_empty() || last <= decimal(end)?)).then_some(first)
}

async fn fetch(client: &Client, asset: &mut Asset, range: Option<&str>) -> Result<reqwest::Response> {
    for _ in 0..=3 {
        let mut req = client
            .get(asset.url.clone())
            .header(header::ACCEPT_ENCODING, "identity");
        if let Some(range) = range.filter(|_| !asset.playlist) {
            req = req.header(header::RANGE, range);
        }
        let response = req.send().await.map_err(|_| INVALID)?;
        match response.status().as_u16() {
            200 | 206 => return Ok(response),
            301 | 302 | 303 | 307 | 308 => {
                let location = response
                    .headers()
                    .get(header::LOCATION)
                    .and_then(|h| h.to_str().ok())
                    .ok_or(INVALID)?;
                asset.url = uri::join(&asset.url, location).ok_or(INVALID)?;
            }
            416 => return Err(StatusCode::RANGE_NOT_SATISFIABLE),
            _ => return Err(INVALID),
        }
    }
    Err(INVALID)
}

async fn manifest(mut upstream: reqwest::Response, source: &Source, asset: &Asset, query: &str) -> Result<Response> {
    if upstream
        .content_length()
        .is_some_and(|size| size > playlist::LIMIT as u64)
    {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = upstream.chunk().await.map_err(|_| INVALID)? {
        if bytes.len() + chunk.len() > playlist::LIMIT {
            return Err(INVALID);
        }
        bytes.extend(chunk);
    }
    let rewritten = source
        .children
        .lock()
        .map_err(|_| INVALID)?
        .rewrite(&bytes, asset, query)
        .ok_or(INVALID)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        rewritten,
    )
        .into_response())
}

fn audio_headers(upstream: &HeaderMap, mime: &str, asset: &Asset) -> Result<HeaderMap> {
    let content_type = match mime {
        "audio/mpeg" | "audio/mp3" | "audio/x-mpeg" => "audio/mpeg",
        "audio/aac" | "audio/aacp" => "audio/aac",
        "audio/mp4" | "video/mp4" => "audio/mp4",
        "video/mp2t" => "video/mp2t",
        "application/octet-stream" | "" => match asset.name.rsplit('.').next() {
            Some("ts") => "video/mp2t",
            Some("mp4") => "audio/mp4",
            Some("aac") => "audio/aac",
            _ => "audio/mpeg",
        },
        _ => return Err(INVALID),
    };
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_static(content_type));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    for name in [header::CONTENT_RANGE, header::CONTENT_LENGTH, header::ACCEPT_RANGES] {
        if let Some(value) = upstream.get(&name) {
            headers.insert(name, value.clone());
        }
    }
    Ok(headers)
}

async fn audio(
    mut upstream: reqwest::Response,
    mime: &str,
    asset: &Asset,
    start: u64,
    cancelled: watch::Receiver<bool>,
    permit: OwnedSemaphorePermit,
) -> Result<Response> {
    let status = upstream.status();
    let headers = audio_headers(upstream.headers(), mime, asset)?;
    let first = upstream.chunk().await.map_err(|_| INVALID)?.ok_or(INVALID)?;
    // Reject a text playlist disguised as an audio resource. Partial media
    // seeks are arbitrary bytes, so only check streams starting at byte zero.
    // Continuous MP3 radio can begin partway through an MPEG frame.
    let radio = mime == "audio/mpeg"
        && upstream.content_length().is_none()
        && first
            .first()
            .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'#' | b'<' | 0xef));
    if start == 0 && !radio && !matches!(first.first(), Some(0x00 | 0x47 | 0xff | b'I')) {
        return Err(INVALID);
    }
    let body = stream::try_unfold(
        (Some(first), upstream, cancelled, permit),
        |(first, mut upstream, cancelled, permit)| async move {
            let chunk = tokio::select! {
                biased;
                () = crate::cancelled(cancelled.clone()) => None,
                chunk = async {
                    if first.is_some() { Ok(first) } else { upstream.chunk().await }
                } => chunk.map_err(|_|io::Error::other("audio stream interrupted"))?,
            };
            Ok::<_, io::Error>(chunk.map(|chunk: Bytes| (chunk, (None, upstream, cancelled, permit))))
        },
    );
    Ok((status, headers, Body::from_stream(body)).into_response())
}
