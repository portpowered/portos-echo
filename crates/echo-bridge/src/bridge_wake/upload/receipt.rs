use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
};
use echo_agent_api::ToolError;
use reqwest::Response;
use std::borrow::Cow;

const BODY_LIMIT: usize = 16 * 1024;
// A multiple of three gives the same base64 prefix whether or not more bytes follow.
pub(super) const FILE_PREFIX: usize = 48;

pub(super) async fn body(
    response: &mut Response,
    secrets: &[String],
    file_prefix: &[u8],
    file_length: u64,
) -> Result<String, ToolError> {
    // A reflected value can start just before the output cap. Allow space for JSON escapes.
    let longest = secrets.iter().map(String::len).max().unwrap_or_default();
    let limit = BODY_LIMIT.saturating_add(longest.max(FILE_PREFIX * 2).saturating_mul(6));
    let mut body = Vec::new();
    while body.len() < limit {
        let Some(chunk) = response.chunk().await.map_err(|error| super::http_error(&error))? else {
            break;
        };
        body.extend_from_slice(&chunk[..chunk.len().min(limit - body.len())]);
    }
    Ok(redact(&body, secrets, file_prefix, file_length))
}

fn redact(body: &[u8], secrets: &[String], file_prefix: &[u8], file_length: u64) -> String {
    let text = utf8_prefix(body);
    let end = text.floor_char_boundary(BODY_LIMIT.min(text.len()));
    let mut hidden = vec![false; end];
    let payload = payload_spellings(file_prefix);
    if !text.trim_start().starts_with(['{', '[', '"']) && payload.iter().any(|value| text.contains(value)) {
        return String::new();
    }
    for secret in secrets {
        for (start, _) in text.match_indices(secret).take_while(|(start, _)| *start < end) {
            hidden[start..end.min(start + secret.len())].fill(true);
        }
    }
    hide_json_values(text, &mut hidden, secrets, &payload, file_prefix, file_length);
    text[..end]
        .char_indices()
        .filter_map(|(index, ch)| (!hidden[index]).then_some(ch))
        .collect()
}

fn utf8_prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default(),
    }
}

fn payload_spellings(prefix: &[u8]) -> Vec<String> {
    if prefix.is_empty() {
        return Vec::new();
    }
    let mut spellings = vec![
        STANDARD.encode(prefix),
        STANDARD_NO_PAD.encode(prefix),
        URL_SAFE.encode(prefix),
        URL_SAFE_NO_PAD.encode(prefix),
        hex::encode(prefix),
        hex::encode_upper(prefix),
        prefix.iter().copied().map(char::from).collect(),
    ];
    if let Ok(text) = std::str::from_utf8(prefix) {
        spellings.push(text.into());
    }
    spellings.sort_unstable();
    spellings.dedup();
    spellings
}

fn hide_json_values(
    text: &str,
    hidden: &mut [bool],
    secrets: &[String],
    payload: &[String],
    file_prefix: &[u8],
    file_length: u64,
) {
    let mut offset = 0;
    while let Some(next) = text[offset..].find(['"', '[']) {
        let start = offset + next + 1;
        if start >= hidden.len() {
            break;
        }
        let rest = &text[start..];
        let quoted = text.as_bytes()[start - 1] == b'"';
        let (len, hide) = if quoted {
            let len = string_end(rest);
            let hide = decode_string(&rest[..len])
                .is_none_or(|decoded| secrets.iter().chain(payload).any(|secret| decoded.contains(secret)));
            (len, hide)
        } else {
            byte_array_end(rest, file_prefix, file_length).map_or((0, false), |len| (len, true))
        };
        if hide {
            let end = (start + len).min(hidden.len());
            hidden[start..end].fill(true);
        }
        offset = (start + len + usize::from(quoted || hide)).min(text.len());
    }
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

fn byte_array_end(text: &str, prefix: &[u8], file_length: u64) -> Option<usize> {
    let (&first, tail) = prefix.split_first()?;
    let mut rest = text.trim_start().strip_prefix(&first.to_string())?.trim_start();
    for byte in tail {
        rest = rest
            .strip_prefix(',')?
            .trim_start()
            .strip_prefix(&byte.to_string())?
            .trim_start();
    }
    if file_length == prefix.len() as u64 {
        return rest.starts_with(']').then_some(text.len() - rest.len());
    }
    rest = rest.strip_prefix(',')?;
    Some(text.len() - rest.len() + rest.find(']').unwrap_or(rest.len()))
}

#[cfg(test)]
#[test]
fn upload_file_receipt_boundary() {
    let secrets = ["fixture-secret".into()];
    let exact = "x".repeat(BODY_LIMIT);
    assert_eq!(redact(exact.as_bytes(), &secrets, &[], 0), exact);
    let prefix = "x".repeat(BODY_LIMIT - 5);
    assert_eq!(
        redact(format!("{prefix}fixture-secret").as_bytes(), &secrets, &[], 0),
        prefix
    );
    assert_eq!(
        redact(format!("{prefix}日本").as_bytes(), &[], &[], 0),
        format!("{prefix}日")
    );
    let prefix = " ".repeat(BODY_LIMIT - 5);
    let escaped = format!(r#"{prefix}"f\u0069xture-secret""#);
    assert_eq!(redact(escaped.as_bytes(), &secrets, &[], 0), format!("{prefix}\""));
    let file = [0xFA; FILE_PREFIX + 3];
    let encoded = format!(r#"{{"echo":"{}","id":"ok"}}"#, STANDARD.encode(file));
    assert_eq!(
        redact(encoded.as_bytes(), &[], &file[..FILE_PREFIX], file.len() as u64),
        r#"{"echo":"","id":"ok"}"#
    );
}
