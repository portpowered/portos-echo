use super::Fault;
use crate::packs::download;
use reqwest::{Client, Response, StatusCode, Url, header};
use std::{net::SocketAddr, path::PathBuf};
use tokio::sync::OnceCell;

pub(super) const RELEASES: &str = "/portpowered/portos-echo/releases/";
pub(super) const LATEST: &str = "https://github.com/portpowered/portos-echo/releases/latest/download/screenpacks.json";

pub(crate) struct Transport {
    pub ca: Option<PathBuf>,
    pub peer: Option<SocketAddr>,
    pub client: OnceCell<Client>,
}

impl Transport {
    async fn client(&self) -> Result<&Client, Fault> {
        self.client
            .get_or_try_init(|| async {
                match &self.ca {
                    Some(path) => download::client(Some(path)).await,
                    None => download::client_builder().build().map_err(|_| crate::packs::Error::Ca),
                }
                .map_err(|_| Fault::Invalid)
            })
            .await
    }

    fn destination(&self, logical: &Url) -> Result<Url, Fault> {
        let Some(peer) = self.peer else {
            return Ok(logical.clone());
        };
        if self.ca.is_none() {
            return Err(Fault::Invalid);
        }
        let mut target = Url::parse(&format!("https://{peer}")).map_err(|_| Fault::Invalid)?;
        target.set_path(logical.path());
        target.set_query(logical.query());
        Ok(target)
    }

    pub async fn get(&self, target: Url, file: &str, limit: usize) -> Result<(Option<String>, Vec<u8>), Fault> {
        let (release, response) = self.response(target, file).await?;
        Ok((release, read(response, limit).await?))
    }

    pub(super) async fn archive(
        &self,
        target: Url,
        destination: &std::path::Path,
        progress: &tokio::sync::Notify,
    ) -> Result<(), crate::packs::Error> {
        let file = target
            .path()
            .rsplit('/')
            .next()
            .ok_or(crate::packs::Error::Url)?
            .to_owned();
        let (_, response) = self
            .response(target, &file)
            .await
            .map_err(|_| crate::packs::Error::Download)?;
        download::body(response, destination, progress).await
    }

    pub(crate) async fn response(&self, mut target: Url, file: &str) -> Result<(Option<String>, Response), Fault> {
        let client = self.client().await?;
        let mut release = None;
        for hop in 0..=3 {
            check_hop(&target, file, &mut release, hop)?;
            let response = client
                .get(self.destination(&target)?)
                .send()
                .await
                .map_err(|error| connection(&error))?;
            match response.status() {
                StatusCode::OK => return Ok((release, response)),
                StatusCode::NOT_FOUND => return Err(Fault::Missing),
                StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
                    if hop < 3 =>
                {
                    let location = response
                        .headers()
                        .get(header::LOCATION)
                        .and_then(|value| value.to_str().ok())
                        .ok_or(Fault::Invalid)?;
                    if location.contains('\\') || location.chars().any(char::is_whitespace) {
                        return Err(Fault::Invalid);
                    }
                    target = target.join(location).map_err(|_| Fault::Invalid)?;
                }
                _ => return Err(Fault::Invalid),
            }
        }
        Err(Fault::Invalid)
    }
}

fn check_hop(url: &Url, file: &str, release: &mut Option<String>, hop: usize) -> Result<(), Fault> {
    if !release_destination(url) {
        return Err(Fault::Invalid);
    }
    if hop == 0 && (url.as_str() == LATEST || url.as_str() == crate::ota::INDEX) {
        return Ok(());
    }
    if url.host_str() == Some("github.com") {
        let (tag, asset) = tag_asset(url).ok_or(Fault::Invalid)?;
        if asset != file || release.as_ref().is_some_and(|prior| prior != tag) {
            return Err(Fault::Invalid);
        }
        if release.is_none() {
            *release = Some(tag.to_owned());
        }
    } else if hop == 0 {
        return Err(Fault::Invalid);
    }
    Ok(())
}

fn connection(error: &reqwest::Error) -> Fault {
    if error.is_connect() || error.is_timeout() {
        Fault::Offline
    } else {
        Fault::Invalid
    }
}

fn release_destination(url: &Url) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
    {
        return false;
    }
    match url.host_str() {
        Some("github.com") => url.path().starts_with(RELEASES) && url.query().is_none(),
        Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => true,
        _ => false,
    }
}

pub(super) fn tag_asset(url: &Url) -> Option<(&str, &str)> {
    if url.host_str() != Some("github.com") || !release_destination(url) {
        return None;
    }
    let path = url.path().strip_prefix(RELEASES)?.strip_prefix("download/v")?;
    let (tag, file) = path.split_once('/')?;
    (crate::packs::manifest::version(tag) && !file.contains('/')).then_some((tag, file))
}

async fn read(mut response: Response, limit: usize) -> Result<Vec<u8>, Fault> {
    if response.content_length().is_some_and(|size| size > limit as u64) {
        return Err(Fault::Invalid);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| connection(&error))? {
        if bytes.len() + chunk.len() > limit {
            return Err(Fault::Invalid);
        }
        bytes.extend(chunk);
    }
    Ok(bytes)
}
