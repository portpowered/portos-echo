//! URLs seen in connection results during a runner turn, kept as hashes
//! only. The trace's tool receipts record them; the screen's render check
//! refuses a picture they name (ADR 0056: it sits with the trace, below both).
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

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
pub struct Seen(Arc<Mutex<Hashes>>);

impl Seen {
    fn lock(&self) -> std::sync::MutexGuard<'_, Hashes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep every URL anywhere in one connection result.
    pub fn record(&self, result: &Value) {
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
    pub fn clear(&self) {
        *self.lock() = Hashes::default();
    }

    /// True when `url` came back in a connection result this turn.
    #[must_use]
    pub fn holds(&self, url: &str) -> bool {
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
