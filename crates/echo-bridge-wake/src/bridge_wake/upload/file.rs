use crate::{bridge_notes::notes_files as files, media::MediaFiles};
use echo_agent_api::ToolError;
use echo_contracts::secret::Secret;
use futures_util::stream;
use reqwest::{Body, multipart::Part};
use rustix::fs::{self, Mode, OFlags};
use sha2::{Digest as _, Sha256};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Component, Path},
};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    sync::oneshot,
};

const CHUNK_BYTES: usize = 16 * 1024;
pub(super) const MATCH_BYTES: usize = 4;
type Digest = Secret<[u8; 32]>;
type UploadPart = (Part, Source);

struct Reader {
    file: tokio::fs::File,
    remaining: u64,
    hash: Sha256,
    complete: Option<oneshot::Sender<Digest>>,
}

pub(super) struct Source {
    file: tokio::fs::File,
    pub(super) length: u64,
    digest: oneshot::Receiver<Digest>,
}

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
    let (body, source) = upload_body(file.into(), length)?;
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
    Ok((part, source))
}

fn upload_body(file: std::fs::File, length: u64) -> Result<(Body, Source), ToolError> {
    let reader = file.try_clone().map_err(|_| ToolError::Transport)?;
    let (complete, digest) = oneshot::channel();
    let reader = Reader {
        file: tokio::fs::File::from_std(reader),
        remaining: length,
        hash: Sha256::new(),
        complete: Some(complete),
    };
    let source = Source {
        file: tokio::fs::File::from_std(file),
        length,
        digest,
    };
    Ok((Body::wrap_stream(stream::try_unfold(reader, read_chunk)), source))
}

impl Source {
    pub(super) fn minimum_match(&self) -> usize {
        usize::try_from(self.length).unwrap_or(usize::MAX).min(MATCH_BYTES)
    }

    /// Use the admitted descriptor and verify the bytes against the finished upload stream.
    pub(super) async fn matches<'a>(&mut self, pending: &HashSet<&'a [u8]>) -> Option<HashSet<&'a [u8]>> {
        let Some(longest) = pending.iter().map(|bytes| bytes.len()).max() else {
            return Some(HashSet::new());
        };
        let width = self.minimum_match();
        let mut by_prefix: HashMap<&[u8], Vec<&[u8]>> = HashMap::new();
        for &needle in pending {
            by_prefix.entry(&needle[..width]).or_default().push(needle);
        }
        let digest = self.digest.try_recv().ok()?;
        self.file.rewind().await.ok()?;
        let mut hash = Sha256::new();
        let overlap = longest - 1;
        let mut buffer = vec![0; CHUNK_BYTES + overlap];
        let mut carry = 0;
        let mut remaining = self.length;
        let mut found = HashSet::new();
        while remaining != 0 {
            let read = chunk_len(remaining);
            let end = carry + read;
            self.file.read_exact(&mut buffer[carry..end]).await.ok()?;
            hash.update(&buffer[carry..end]);
            remaining -= read as u64;
            // Keep starts that may need bytes from the next read to match a full candidate.
            let starts = if remaining == 0 {
                end
            } else {
                end.saturating_sub(overlap)
            };
            for (start, prefix) in buffer[..end].windows(width).take(starts).enumerate() {
                if let Some(needles) = by_prefix.get(prefix) {
                    found.extend(
                        needles
                            .iter()
                            .copied()
                            .filter(|needle| buffer[start..end].starts_with(needle)),
                    );
                }
            }
            carry = end - starts;
            buffer.copy_within(starts..end, 0);
        }
        (hash.finalize()[..] == digest.expose()[..]).then_some(found)
    }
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

async fn read_chunk(mut reader: Reader) -> io::Result<Option<(Vec<u8>, Reader)>> {
    if reader.remaining == 0 {
        return Ok(None);
    }
    let capacity = chunk_len(reader.remaining);
    let mut bytes = vec![0; capacity];
    reader.file.read_exact(&mut bytes).await?;
    reader.hash.update(&bytes);
    reader.remaining -= capacity as u64;
    if reader.remaining == 0
        && let Some(complete) = reader.complete.take()
    {
        let _ = complete.send(Secret::new(std::mem::take(&mut reader.hash).finalize().into()));
    }
    Ok(Some((bytes, reader)))
}

fn chunk_len(remaining: u64) -> usize {
    usize::try_from(remaining).unwrap_or(usize::MAX).min(CHUNK_BYTES)
}

#[cfg(test)]
#[tokio::test]
async fn upload_file_disregards_receipt_when_sent_bytes_change() {
    use std::io::Write as _;

    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"new!").unwrap();
    let (complete, digest) = oneshot::channel();
    assert!(complete.send(Secret::new(Sha256::digest(b"sent").into())).is_ok());
    let mut source = Source {
        file: tokio::fs::File::from_std(file),
        length: 4,
        digest,
    };
    assert_eq!(source.matches(&HashSet::from([b"sent".as_slice()])).await, None);
}
