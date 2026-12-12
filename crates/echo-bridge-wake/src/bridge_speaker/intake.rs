//! Two bounded intake paths. No remote or filesystem detail enters tool results.
use super::clip::{ClipError, LIMIT, check_size};
use crate::bridge_notes::notes_files as files;
use reqwest::{Client, ClientBuilder, Url};
use rustix::{
    fd::OwnedFd,
    fs::{self, Mode, OFlags},
    io::Errno,
};
use std::{
    ffi::OsStr,
    io::Read,
    path::{Component, Path},
    time::Duration,
};

pub(super) fn url(value: &str) -> Result<Url, ClipError> {
    let url = Url::parse(value).map_err(|_| ClipError::InvalidArguments)?;
    if !value.starts_with("https://") || !public_request(&url) {
        return Err(ClipError::InvalidArguments);
    }
    Ok(url)
}

fn public_request(url: &Url) -> bool {
    url.scheme() == "https" && url.has_host() && url.username().is_empty() && url.password().is_none()
}

pub(super) fn https_builder() -> ClientBuilder {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .referer(false)
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && public_request(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
}

pub(super) async fn fetch(client: &Client, url: Url) -> Result<Vec<u8>, ClipError> {
    let mut response = client.get(url).send().await.map_err(|_| ClipError::Fetch)?;
    if !response.status().is_success() {
        return Err(ClipError::Fetch);
    }
    if response.content_length().is_some_and(|size| size > LIMIT as u64) {
        return Err(ClipError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ClipError::Fetch)? {
        check_size(bytes.len().saturating_add(chunk.len()))?;
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) fn read(home: &Path, path: &str) -> Result<Vec<u8>, ClipError> {
    let path = validate_path(path)?;
    let mut matches = ["media", "workspace"].into_iter().filter_map(|name| {
        let relative = if path.is_absolute() {
            path.strip_prefix(home.join(name)).ok()?
        } else {
            path
        };
        open_file(home, name, relative).transpose()
    });
    let file = matches.next().ok_or(ClipError::InvalidArguments)??;
    if matches.next().is_some() {
        return Err(ClipError::InvalidArguments);
    }
    let size = files::regular(&fs::fstat(&file).map_err(|_| ClipError::InvalidArguments)?)
        .map_err(|_| ClipError::InvalidArguments)?;
    let size = usize::try_from(size).map_err(|_| ClipError::TooLarge)?;
    check_size(size)?;
    let mut bytes = Vec::with_capacity(size);
    std::fs::File::from(file)
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ClipError::InvalidArguments)?;
    check_size(bytes.len())?;
    Ok(bytes)
}

pub(super) fn validate_path(path: &str) -> Result<&Path, ClipError> {
    if path.is_empty() || path.len() > 4096 || path.contains(['\0', '\\']) || path.split('/').any(|part| part == "..") {
        return Err(ClipError::InvalidArguments);
    }
    Ok(Path::new(path))
}

fn open_file(home: &Path, root: &str, relative: &Path) -> Result<Option<OwnedFd>, ClipError> {
    let Some(mut parent) = files::root_named(home, root, false).map_err(|_| ClipError::InvalidArguments)? else {
        return Ok(None);
    };
    let name = relative.file_name().ok_or(ClipError::InvalidArguments)?;
    for part in relative.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(part) = part else {
            return Err(ClipError::InvalidArguments);
        };
        let Some(next) = files::directory(&parent, part, false).map_err(|_| ClipError::InvalidArguments)? else {
            return Ok(None);
        };
        parent = next;
    }
    open_regular(&parent, name)
}

fn open_regular(parent: &OwnedFd, name: &OsStr) -> Result<Option<OwnedFd>, ClipError> {
    match fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => Ok(Some(file)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(ClipError::InvalidArguments),
    }
}
