use super::file::{MATCH_BYTES, Source};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use echo_agent_api::ToolError;
use reqwest::Response;
use std::{borrow::Cow, collections::HashSet, ops::Range};

const BODY_LIMIT: usize = 16 * 1024;
// Allow a candidate past the cap to finish across JSON escapes and byte-array delimiters.
const REFLECTION_LOOKAHEAD: usize = 6 * (MATCH_BYTES + 2);

pub(super) async fn body(
    response: &mut Response,
    secrets: &[String],
    source: &mut Source,
) -> Result<String, ToolError> {
    let longest = secrets.iter().map(String::len).max().unwrap_or_default();
    let limit = BODY_LIMIT.saturating_add(longest.saturating_mul(6).max(REFLECTION_LOOKAHEAD));
    let mut bytes = Vec::new();
    while bytes.len() < limit {
        let Some(chunk) = response.chunk().await.map_err(|error| super::http_error(&error))? else {
            break;
        };
        bytes.extend_from_slice(&chunk[..chunk.len().min(limit - bytes.len())]);
    }
    let width = source.minimum_match();
    let mut receipt = Receipt::new(utf8_prefix(&bytes), secrets, width, bytes.len() == limit);
    let Some(found) = source.matches(&receipt.needles(width)).await else {
        // An early response or a concurrent file change can leave the sent bytes unverified.
        return Ok(String::new());
    };
    let reflected: Vec<_> = receipt
        .candidates
        .iter()
        .filter(|candidate| candidate.spellings.iter().any(|bytes| found.contains(bytes.as_slice())))
        .map(|candidate| candidate.span.clone())
        .collect();
    for span in reflected {
        receipt.hide(span);
    }
    Ok(receipt.render())
}

struct Candidate {
    span: Range<usize>,
    spellings: Vec<Vec<u8>>,
}

impl Candidate {
    fn text(span: Range<usize>, text: &str, truncated: bool) -> Self {
        // Match complete values and words, including punctuation next to an echoed word.
        let words = text.split_whitespace().flat_map(|word| {
            let tokens = word.split(|ch: char| ch.is_ascii_punctuation());
            std::iter::once(word).chain(tokens.filter(move |token| !token.is_empty() && *token != word))
        });
        let values = std::iter::once(text).chain(words.filter(|word| *word != text));
        let mut spellings = Vec::new();
        for value in values {
            spellings.push(value.as_bytes().to_vec());
            if !value.is_ascii()
                && let Some(bytes) = value.chars().map(|ch| u8::try_from(u32::from(ch)).ok()).collect()
            {
                spellings.push(bytes);
            }
        }
        let mut tokens = text
            .split(|ch: char| !(ch.is_ascii_alphanumeric() || "+/-_".contains(ch)))
            .peekable();
        while let Some(token) = tokens.next() {
            let partial = truncated && tokens.peek().is_none();
            let hex_len = if partial { token.len() & !1 } else { token.len() };
            if let Ok(bytes) = hex::decode(&token[..hex_len]) {
                spellings.push(bytes);
            }
            if let Some(bytes) = decode_base64(token, partial) {
                spellings.push(bytes);
            }
        }
        Self { span, spellings }
    }
}

struct Receipt<'a> {
    text: &'a str,
    hidden: Vec<bool>,
    candidates: Vec<Candidate>,
}

impl<'a> Receipt<'a> {
    fn new(text: &'a str, secrets: &[String], width: usize, truncated: bool) -> Self {
        let end = text.floor_char_boundary(BODY_LIMIT.min(text.len()));
        let mut receipt = Self {
            text,
            hidden: vec![false; end],
            candidates: Vec::new(),
        };
        for secret in secrets {
            for (start, _) in text.match_indices(secret).take_while(|(start, _)| *start < end) {
                receipt.hide(start..start + secret.len());
            }
        }
        if text.trim_start().starts_with(['{', '[', '"']) {
            receipt.collect_json(secrets, width, truncated);
        } else if width != 0 {
            receipt.candidates.push(Candidate::text(0..end, text, truncated));
        }
        receipt
    }

    fn collect_json(&mut self, secrets: &[String], width: usize, truncated: bool) {
        let mut offset = 0;
        while let Some(next) = self.text[offset..].find(['"', '[']) {
            let start = offset + next + 1;
            if start >= self.hidden.len() {
                break;
            }
            let rest = &self.text[start..];
            if self.text.as_bytes()[start - 1] == b'"' {
                let len = string_end(rest);
                let span = start..start + len;
                match decode_string(&rest[..len]) {
                    Some(decoded) if !secrets.iter().any(|secret| decoded.contains(secret)) => {
                        if width != 0 {
                            self.candidates
                                .push(Candidate::text(span, &decoded, truncated && len == rest.len()));
                        }
                    }
                    _ => self.hide(span),
                }
                offset = (start + len + 1).min(self.text.len());
            } else if let Some((len, bytes)) = byte_array(rest) {
                if width != 0 {
                    self.candidates.push(Candidate {
                        span: start..start + len,
                        spellings: vec![bytes],
                    });
                }
                offset = (start + len + 1).min(self.text.len());
            } else {
                offset = start;
            }
        }
    }

    fn needles(&self, width: usize) -> HashSet<&[u8]> {
        self.candidates
            .iter()
            .flat_map(|candidate| candidate.spellings.iter().map(Vec::as_slice))
            .filter(|bytes| bytes.len() >= width)
            .collect()
    }

    fn hide(&mut self, span: Range<usize>) {
        let end = span.end.min(self.hidden.len());
        self.hidden[span.start..end].fill(true);
    }

    fn render(self) -> String {
        self.text[..self.hidden.len()]
            .char_indices()
            .filter_map(|(index, ch)| (!self.hidden[index]).then_some(ch))
            .collect()
    }
}

fn utf8_prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
    }
}

fn decode_base64(token: &str, partial: bool) -> Option<Vec<u8>> {
    let decode = |token| {
        STANDARD_NO_PAD
            .decode(token)
            .or_else(|_| URL_SAFE_NO_PAD.decode(token))
            .ok()
    };
    decode(token).or_else(|| {
        // A token cut by the lookahead may end in an unfinished base64 group.
        if partial {
            decode(&token[..token.len() / 4 * 4])
        } else {
            None
        }
    })
}

fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return index,
            _ => {}
        }
    }
    text.len()
}

fn decode_string(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains('\\') {
        return Some(Cow::Borrowed(text));
    }
    let decode = |part| {
        serde_json::from_str::<String>(&format!("\"{part}\""))
            .ok()
            .map(Cow::Owned)
    };
    // The lookahead can end within an escape or a surrogate pair in an otherwise safe string.
    decode(text).or_else(|| {
        text.rmatch_indices('\\')
            .take_while(|(index, _)| text.len() - index < 12)
            .find_map(|(index, _)| decode(&text[..index]))
    })
}

fn byte_array(text: &str) -> Option<(usize, Vec<u8>)> {
    let mut rest = text.trim_start();
    let mut bytes = Vec::new();
    while !rest.starts_with(']') && !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        bytes.push(rest[..digits].parse().ok()?);
        rest = rest[digits..].trim_start();
        if let Some(next) = rest.strip_prefix(',') {
            rest = next.trim_start();
        } else if !rest.starts_with(']') && !rest.is_empty() {
            return None;
        }
    }
    Some((text.len() - rest.len(), bytes))
}

#[cfg(test)]
#[test]
fn upload_file_receipt_boundary() {
    let secrets = ["fixture-secret".into()];
    let exact = "x".repeat(BODY_LIMIT);
    assert_eq!(Receipt::new(&exact, &secrets, 0, false).render(), exact);
    let prefix = "x".repeat(BODY_LIMIT - 5);
    assert_eq!(
        Receipt::new(&format!("{prefix}fixture-secret"), &secrets, 0, false).render(),
        prefix
    );
    assert_eq!(
        Receipt::new(&format!("{prefix}日本"), &[], 0, false).render(),
        format!("{prefix}日")
    );
    let prefix = " ".repeat(BODY_LIMIT - 5);
    let escaped = format!(r#"{prefix}"f\u0069xture-secret""#);
    assert_eq!(
        Receipt::new(&escaped, &secrets, 0, false).render(),
        format!("{prefix}\"")
    );
}
