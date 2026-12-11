//! The bridge's checks on what a `screen_render` batch would show, after the
//! contract's own (`echo_screen_contract::a2ui::validate`), which sees only
//! literals. They read each URL as the page would resolve it, through the
//! data model: a resolved media URL follows the same scheme and local path
//! rules as a literal, and a picture whose URL came
//! back in a connected service's result during this runner turn is never
//! shown (an email's inline image or tracking pixel).
use super::{store::Surface, tools::Refusal};
use echo_screen_contract::a2ui::{Kind, validate::local_media, values::Dynamic, values::DynamicString};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

/// The reason a refused picture gives the model.
pub(super) const CONNECTOR_IMAGE: &str = "images from connected services are not shown";
/// More URLs than this in one turn's results refuse every picture until it ends.
const HASHES_MAX: usize = 4096;
/// A URL ends at whitespace, a quote or an angle bracket (HTML and JSON text).
const URL_END: &[char] = &['"', '\'', '<', '>', '`', '\\'];
/// What prose or markdown may close a URL with.
const TRAILING: &[char] = &['.', ',', ';', ':', '!', '?', ')', ']', '}', '*'];

#[derive(Default)]
struct Hashes {
    seen: HashSet<[u8; 32]>,
    full: bool,
}

/// URLs seen in connection results during the current runner turn, kept as
/// SHA-256 hashes only and dropped when the turn ends. Clones share one set.
#[derive(Clone, Default)]
pub(crate) struct Seen(Arc<Mutex<Hashes>>);

impl Seen {
    fn lock(&self) -> std::sync::MutexGuard<'_, Hashes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep every URL anywhere in one connection result.
    pub(crate) fn record(&self, result: &Value) {
        let mut hashes = self.lock();
        strings(result, &mut |text| {
            urls(text, &mut |url| {
                if hashes.seen.len() >= HASHES_MAX {
                    hashes.full = true;
                } else {
                    hashes.seen.insert(digest(url));
                }
            });
        });
    }

    /// The runner turn ended: nothing it read is held any longer.
    pub(crate) fn clear(&self) {
        *self.lock() = Hashes::default();
    }

    /// True when `url` came back in a connection result this turn.
    pub(crate) fn holds(&self, url: &str) -> bool {
        let hashes = self.lock();
        hashes.full || hashes.seen.contains(&digest(url.trim()))
    }
}

fn digest(url: &str) -> [u8; 32] {
    Sha256::digest(url.replace("&amp;", "&").as_bytes()).into()
}

/// Every string in `value`, and in any JSON a string holds.
fn strings(value: &Value, visit: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) => {
            visit(text);
            if let Ok(inner) = serde_json::from_str::<Value>(text)
                && !inner.is_string()
            {
                strings(&inner, visit);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| strings(item, visit)),
        Value::Object(fields) => fields.values().for_each(|item| strings(item, visit)),
        _ => {}
    }
}

/// Each `http:` or `https:` URL in `text`, as written and as prose or
/// markdown would end it.
fn urls(text: &str, add: &mut impl FnMut(&str)) {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(start) = ["https://", "http://"]
        .iter()
        .filter_map(|scheme| lower[from..].find(scheme))
        .min()
        .map(|offset| from + offset)
    {
        let tail = &text[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || URL_END.contains(&c))
            .unwrap_or(tail.len());
        let token = &tail[..end];
        for cut in [Some(token), token.split(')').next(), token.split(']').next()]
            .into_iter()
            .flatten()
        {
            add(cut);
            add(cut.trim_end_matches(TRAILING));
        }
        from = start + end.max(1);
    }
}

/// Check the surface as the page would show it now.
pub(super) fn surface(surface: Option<&Surface>, seen: &Seen) -> Result<(), Refusal> {
    let Some(surface) = surface else {
        return Ok(());
    };
    let model = Value::Object(surface.model().clone());
    for component in surface.components() {
        let id = component.common.id.as_str();
        match &component.kind {
            Kind::Image(image) => media(id, &image.url, &model, Some(seen), true)?,
            Kind::Video(video) => {
                media(id, &video.url, &model, None, false)?;
                if let Some(poster) = &video.poster_url {
                    media(id, poster, &model, Some(seen), false)?;
                }
            }
            Kind::AudioPlayer(audio) => media(id, &audio.url, &model, None, false)?,
            Kind::Gallery(gallery) => {
                for image in &gallery.images {
                    picture(id, &image.url, seen)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Check resolved URLs against the component's existing scheme and path rules.
fn media(
    id: &str,
    url: &DynamicString,
    model: &Value,
    pictures: Option<&Seen>,
    local_image: bool,
) -> Result<(), Refusal> {
    for value in resolved(url, model) {
        if !(value.starts_with("https://") || local_image && local_media(value)) {
            return Err(Refusal::new("url", id, "URLs are https"));
        }
        if let Some(seen) = pictures {
            picture(id, value, seen)?;
        }
    }
    Ok(())
}

fn picture(id: &str, url: &str, seen: &Seen) -> Result<(), Refusal> {
    if seen.holds(url) {
        return Err(Refusal::new("connector_image", id, CONNECTOR_IMAGE));
    }
    Ok(())
}

/// The strings a URL can resolve to. An absolute binding reads its pointer;
/// a relative one (inside a template) could read any list item, so every
/// place in the model it could name counts.
fn resolved<'a>(url: &'a DynamicString, model: &'a Value) -> Vec<&'a str> {
    match url {
        Dynamic::Literal(url) => vec![url.as_str()],
        Dynamic::Binding(binding) if binding.path.starts_with('/') => model
            .pointer(&binding.path)
            .and_then(Value::as_str)
            .into_iter()
            .collect(),
        Dynamic::Binding(binding) => {
            let pointer = format!("/{}", binding.path);
            let mut found = Vec::new();
            let mut pending = vec![model];
            while let Some(node) = pending.pop() {
                found.extend(node.pointer(&pointer).and_then(Value::as_str));
                match node {
                    Value::Array(items) => pending.extend(items),
                    Value::Object(fields) => pending.extend(fields.values()),
                    _ => {}
                }
            }
            found
        }
        Dynamic::Call(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
