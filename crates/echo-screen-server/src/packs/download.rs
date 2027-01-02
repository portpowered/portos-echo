use super::{Error, TRANSFER_LIMIT};
use reqwest::{Client, Url};
use std::{path::Path, time::Duration};
use tokio::{io::AsyncWriteExt, sync::Notify};

/// A download fails when no byte arrives for this long. A slow link that
/// keeps moving is never cut off by a fixed budget.
pub(super) const IDLE: Duration = Duration::from_secs(30);
/// The whole download's cap: 65 MiB at about 55 KiB/s.
pub(super) const CAP: Duration = Duration::from_mins(20);

pub(super) fn url(value: &str) -> Result<Url, Error> {
    let url = Url::parse(value).map_err(|_| Error::Url)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || value.split('/').nth(2).is_some_and(|authority| authority.contains('@'))
        || value.contains('\\')
        || value.chars().any(char::is_whitespace)
    {
        return Err(Error::Url);
    }
    Ok(url)
}

pub(super) async fn client(ca: Option<&Path>) -> Result<Client, Error> {
    let ca = ca.ok_or(Error::Ca)?;
    trusted_builder(ca)
        .await
        .ok_or(Error::Ca)?
        .build()
        .map_err(|_| Error::Ca)
}

pub(crate) async fn trusted_builder(ca: &Path) -> Option<reqwest::ClientBuilder> {
    trusted_roots(ca).await.ok()
}

async fn trusted_roots(ca: &Path) -> Result<reqwest::ClientBuilder, Error> {
    let file = tokio::fs::File::open(ca).await.map_err(|_| Error::Ca)?;
    let mut pem = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut tokio::io::AsyncReadExt::take(file, 1_048_577), &mut pem)
        .await
        .map_err(|_| Error::Ca)?;
    if pem.len() > 1_048_576 {
        return Err(Error::Ca);
    }
    let roots = reqwest::Certificate::from_pem_bundle(&pem).map_err(|_| Error::Ca)?;
    if roots.is_empty() {
        return Err(Error::Ca);
    }
    let mut builder = client_builder().tls_built_in_root_certs(false);
    for root in roots {
        builder = builder.add_root_certificate(root);
    }
    Ok(builder)
}

pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
}

/// Run `fetch` until it ends, `progress` stays silent for `IDLE`, or `CAP`.
pub(super) async fn bounded(fetch: impl Future<Output = Result<(), Error>>, progress: &Notify) -> Result<(), Error> {
    tokio::select! {
        result = fetch => result,
        () = stalled(progress) => Err(Error::Deadline),
        () = tokio::time::sleep(CAP) => Err(Error::Deadline),
    }
}

async fn stalled(progress: &Notify) {
    // A notification sent while nobody waits is kept for the next wait.
    while tokio::time::timeout(IDLE, progress.notified()).await.is_ok() {}
}

pub(super) async fn fetch(client: &Client, initial: &str, destination: &Path, progress: &Notify) -> Result<(), Error> {
    let mut target = url(initial)?;
    for redirects in 0..=3 {
        let response = client.get(target.clone()).send().await.map_err(|_| Error::Download)?;
        if response.status().is_redirection() {
            if redirects == 3 {
                return Err(Error::Download);
            }
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(Error::Download)?;
            let next = target.join(location).map_err(|_| Error::Url)?;
            target = url(next.as_str())?;
            continue;
        }
        if !response.status().is_success() {
            return Err(Error::Download);
        }
        return body(response, destination, progress).await;
    }
    Err(Error::Download)
}

/// Write the response body to `destination`, signalling `progress` for the
/// headers and for every chunk.
pub(super) async fn body(mut response: reqwest::Response, destination: &Path, progress: &Notify) -> Result<(), Error> {
    progress.notify_one();
    if response.content_length().is_some_and(|n| n > TRANSFER_LIMIT) {
        return Err(Error::Transfer);
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(destination)
        .await
        .map_err(|_| Error::Storage)?;
    let mut count = 0_u64;
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Download)? {
        count = count.checked_add(chunk.len() as u64).ok_or(Error::Transfer)?;
        if count > TRANSFER_LIMIT {
            return Err(Error::Transfer);
        }
        file.write_all(&chunk).await.map_err(|_| Error::Storage)?;
        progress.notify_one();
    }
    file.flush().await.map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Instant, sleep};

    /// A transfer that signals progress every `step`, `steps` times.
    async fn trickle(progress: &Notify, step: Duration, steps: u32) -> Result<(), Error> {
        for _ in 0..steps {
            sleep(step).await;
            progress.notify_one();
        }
        Ok(())
    }

    // T1: under a paused clock, a download that keeps moving runs well past
    // the old fixed 60 s budget; silence for `IDLE` fails it.
    #[tokio::test(start_paused = true)]
    async fn pack_download_slow_but_moving_outlives_the_old_budget_and_silence_fails() {
        let progress = Notify::new();
        let started = Instant::now();
        let step = IDLE.saturating_sub(Duration::from_secs(1));
        assert_eq!(bounded(trickle(&progress, step, 20), &progress).await, Ok(()));
        assert_eq!(started.elapsed(), step * 20);
        assert!(started.elapsed() > Duration::from_secs(60));

        let progress = Notify::new();
        let started = Instant::now();
        let silent = trickle(&progress, IDLE + Duration::from_secs(1), 1);
        assert_eq!(bounded(silent, &progress).await, Err(Error::Deadline));
        assert_eq!(started.elapsed(), IDLE);
    }

    // T1: progress alone never extends a download past the overall cap.
    #[tokio::test(start_paused = true)]
    async fn pack_download_overall_cap_bounds_a_trickle() {
        let progress = Notify::new();
        let started = Instant::now();
        let endless = trickle(&progress, Duration::from_secs(1), u32::MAX);
        assert_eq!(bounded(endless, &progress).await, Err(Error::Deadline));
        assert_eq!(started.elapsed(), CAP);
    }
}
