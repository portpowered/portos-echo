use crate::{bridge_notes::notes_files as files, media::MediaFiles};
use echo_agent_api::ToolError;
use echo_contracts::secret::Secret;
use futures_util::{StreamExt as _, stream};
use reqwest::{Body, multipart::Part};
use rustix::fs::{self, Mode, OFlags};
use std::{
    io::{self, Read as _},
    path::{Component, Path},
};
use tokio::io::AsyncReadExt;

type Reader = (tokio::fs::File, u64);
type UploadPart = (Part, u64, Secret<Vec<u8>>);

pub(super) fn part(home: &Path, path: &str) -> Result<UploadPart, ToolError> {
    let (root, relative) = within_root(home, path).ok_or(ToolError::Denied)?;
    let name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(ToolError::Denied)?;
    if root == "media" {
        validate_published(home, relative)?;
    }
    let mut parent = files::root_named(home, root, false)
        .ok()
        .flatten()
        .ok_or(ToolError::Denied)?;
    for part in relative.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(part) = part else {
            return Err(ToolError::Denied);
        };
        parent = files::directory(&parent, part, false)
            .ok()
            .flatten()
            .ok_or(ToolError::Denied)?;
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = fs::openat(&parent, name, flags, Mode::empty()).map_err(|_| ToolError::Denied)?;
    let stat = fs::fstat(&file).map_err(|_| ToolError::Denied)?;
    let length = files::regular(&stat).map_err(|_| ToolError::Denied)?;
    let (body, prefix) = upload_body(file.into(), length)?;
    let mime = match relative
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        _ => "application/octet-stream",
    };
    let part = Part::stream_with_length(body, length)
        .file_name(name.to_owned())
        .mime_str(mime)
        .map_err(|_| ToolError::Transport)?;
    Ok((part, length, prefix))
}

fn upload_body(mut file: std::fs::File, length: u64) -> Result<(Body, Secret<Vec<u8>>), ToolError> {
    // Inspect and send the same bytes from the same descriptor, even if the file changes later.
    let size = usize::try_from(length.min(super::receipt::FILE_PREFIX as u64)).map_err(|_| ToolError::Transport)?;
    let mut prefix = vec![0; size];
    file.read_exact(&mut prefix).map_err(|_| ToolError::Transport)?;
    let remaining = length - prefix.len() as u64;
    let file = tokio::fs::File::from_std(file);
    let first = stream::iter((!prefix.is_empty()).then(|| Ok(prefix.clone())));
    let rest = stream::try_unfold((file, remaining), read_chunk);
    Ok((Body::wrap_stream(first.chain(rest)), Secret::new(prefix)))
}

fn within_root<'a>(home: &Path, raw: &'a str) -> Option<(&'static str, &'a Path)> {
    if raw.is_empty() || raw.contains(['\0', '\\']) || raw.split('/').any(|part| part == "..") {
        return None;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        let relative = path.strip_prefix(home).ok()?;
        return root_prefix(relative);
    }
    root_prefix(path).or(Some(("workspace", path)))
}

fn root_prefix(path: &Path) -> Option<(&'static str, &Path)> {
    ["media", "workspace"]
        .into_iter()
        .find_map(|root| path.strip_prefix(root).ok().map(|rest| (root, rest)))
}

fn validate_published(home: &Path, relative: &Path) -> Result<(), ToolError> {
    let Some(Component::Normal(dir)) = relative.components().next() else {
        return Err(ToolError::Denied);
    };
    if dir == "photos" || dir == "images" {
        let relative = relative.to_str().ok_or(ToolError::Denied)?;
        MediaFiles::new(home)
            .resolve(&format!("/media/{relative}"))
            .ok_or(ToolError::Denied)?;
    }
    Ok(())
}

async fn read_chunk((mut file, remaining): Reader) -> io::Result<Option<(Vec<u8>, Reader)>> {
    if remaining == 0 {
        return Ok(None);
    }
    let capacity = usize::try_from(remaining.min(16 * 1024)).map_err(io::Error::other)?;
    let mut bytes = vec![0; capacity];
    let read = file.read(&mut bytes).await?;
    if read == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    bytes.truncate(read);
    Ok(Some((bytes, (file, remaining - read as u64))))
}
