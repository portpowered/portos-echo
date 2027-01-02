//! Rewrite every fetchable HLS address. Only clear VOD and conventional live
//! audio playlists are accepted. An unfamiliar extension cannot issue a fetch.
use super::uri;
use reqwest::Url;
use std::collections::VecDeque;

const MAX_URLS: usize = 1024;
const MAX_BYTES: usize = 2 * 1024 * 1024;
pub(super) const LIMIT: usize = 512 * 1024;

#[derive(Clone)]
pub(super) struct Asset {
    pub url: Url,
    pub depth: u8,
    pub playlist: bool,
    pub name: String,
}

impl Asset {
    pub fn root(url: Url) -> Self {
        let playlist = hls(&url);
        let name = if playlist { "0.m3u8" } else { "0.mp3" }.to_owned();
        Self {
            url,
            depth: 0,
            playlist,
            name,
        }
    }
}

pub(super) fn hls(url: &Url) -> bool {
    url.path().to_ascii_lowercase().ends_with(".m3u8")
}

#[derive(Default)]
pub(super) struct Children {
    entries: VecDeque<Asset>,
    serial: u64,
    bytes: usize,
}

impl Children {
    pub fn get(&self, name: &str) -> Option<Asset> {
        self.entries.iter().find(|entry| entry.name == name).cloned()
    }

    fn register(&mut self, url: Url, playlist: bool, depth: u8) -> Option<String> {
        if depth > 5 || (!playlist && hls(&url)) {
            return None;
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.url == url && entry.depth == depth && entry.playlist == playlist)
        {
            let entry = self.entries.remove(index)?;
            let name = entry.name.clone();
            self.entries.push_back(entry);
            return Some(name);
        }
        let suffix = if playlist {
            "m3u8"
        } else {
            match url.path().rsplit('.').next()? {
                "mp3" => "mp3",
                "aac" => "aac",
                "m4s" | "mp4" | "m4a" => "mp4",
                _ => "ts",
            }
        };
        self.serial = self.serial.checked_add(1)?;
        let name = format!("{}.{suffix}", self.serial);
        self.bytes += url.as_str().len();
        self.entries.push_back(Asset {
            url,
            depth,
            playlist,
            name: name.clone(),
        });
        while self.entries.len() > MAX_URLS || self.bytes > MAX_BYTES {
            // Preserve the active variants as an unbounded live stream rolls.
            let index = self.entries.iter().position(|entry| !entry.playlist).unwrap_or(0);
            self.bytes -= self.entries.remove(index)?.url.as_str().len();
        }
        Some(name)
    }

    pub fn rewrite(&mut self, input: &[u8], parent: &Asset, query: &str) -> Option<String> {
        let mut lines = std::str::from_utf8(input).ok()?.lines();
        if lines.next()? != "#EXTM3U" || input.len() > LIMIT {
            return None;
        }
        let mut output = String::from("#EXTM3U\n");
        let mut next = None;
        let mut count = 0;
        let mut local = |raw: &str, playlist| {
            count += 1;
            if count > 512 {
                return None;
            }
            let url = uri::join(&parent.url, raw)?;
            let name = self.register(url, playlist, parent.depth + 1)?;
            Some(format!("{name}?{query}"))
        };
        for line in lines {
            if line.is_empty() {
                continue;
            }
            if line.chars().any(char::is_control) || line.contains("{$") {
                return None;
            }
            if let Some(tag) = line.strip_prefix('#') {
                match tag.split(':').next()? {
                    "EXTINF" if next.is_none() => next = Some(false),
                    "EXT-X-STREAM-INF" if next.is_none() => next = Some(true),
                    "EXT-X-MAP" | "EXT-X-MEDIA" => {
                        let rewritten = rewrite_attribute(line, &mut local)?;
                        output.push_str(&rewritten);
                        output.push('\n');
                        continue;
                    }
                    "EXT-X-KEY" if tag == "EXT-X-KEY:METHOD=NONE" => continue,
                    "EXT-X-VERSION"
                    | "EXT-X-TARGETDURATION"
                    | "EXT-X-MEDIA-SEQUENCE"
                    | "EXT-X-DISCONTINUITY"
                    | "EXT-X-DISCONTINUITY-SEQUENCE"
                    | "EXT-X-ENDLIST"
                    | "EXT-X-PLAYLIST-TYPE"
                    | "EXT-X-BYTERANGE"
                    | "EXT-X-PROGRAM-DATE-TIME"
                    | "EXT-X-INDEPENDENT-SEGMENTS"
                    | "EXT-X-GAP"
                    | "EXT-X-START" => (),
                    _ if !tag.starts_with("EXT") && !tag.starts_with(char::is_whitespace) => continue,
                    _ => return None,
                }
                if tag.contains("URI") || tag.contains("://") {
                    return None;
                }
                output.push_str(line);
            } else {
                output.push_str(&local(line, next.take()?)?);
            }
            output.push('\n');
        }
        (next.is_none() && count > 0).then_some(output)
    }
}

fn rewrite_attribute(line: &str, local: &mut impl FnMut(&str, bool) -> Option<String>) -> Option<String> {
    let playlist = line.starts_with("#EXT-X-MEDIA:");
    if playlist && !line.contains("TYPE=AUDIO") {
        return None;
    }
    if playlist && !line.contains("URI") && !line.contains("://") {
        return Some(line.to_owned());
    }
    if line.matches("URI").count() != 1 {
        return None;
    }
    let (before, value) = line.split_once("URI=\"")?;
    let (url, after) = value.split_once('"')?;
    if !before.ends_with([':', ',']) || before.contains("://") || after.contains("://") {
        return None;
    }
    let path = local(url, playlist)?;
    Some(format!("{before}URI=\"{path}\"{after}"))
}
