//! Payload rules apply only to the authored delegation vocabulary. A
//! connection's tool and screen controls leave content-free rows whatever
//! `trace.payloads` says: their arguments and results can hold a connected
//! service's content (mail, pages, calendars), so only byte counts remain.
use crate::Error;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub(super) const FIELDS: [&str; 4] = ["task", "request", "response", "answer"];
pub(super) const CAP: usize = 65536;

pub(super) fn event(event: &str) -> bool {
    matches!(
        event,
        "delegation.created" | "session.delegation.created" | "delegation.tool" | "delegation.resolved"
    )
}

/// True for a connection's tool namespace: every `ChatGPT` connector
/// (`mcp__codex_apps__<runtimeName>`, and `mcp__codex_apps` for an item that
/// names only its server) and each configured device connection's
/// `mcp__<name>`. `configured` holds the device connections' names; it stays
/// empty until they can be configured. Bridge-owned Port OS is never one.
pub fn is_connection_namespace(ns: &str, configured: &BTreeSet<String>) -> bool {
    if ns == "mcp__codex_apps" || ns.starts_with("mcp__codex_apps__") {
        return true;
    }
    ns.strip_prefix("mcp__")
        .is_some_and(|name| name != "portos" && configured.contains(name))
}

/// Make `fields` a content-free row: the namespace, when there is one, and
/// the byte counts of the arguments and the result. `prepare` drops every
/// payload field such a row still carries.
pub(super) fn content_free(fields: &mut Value, namespace: Option<&str>, arguments: &Value, result: &Value) {
    fields["content_free"] = true.into();
    if let Some(namespace) = namespace {
        fields["namespace"] = namespace.into();
    }
    fields["arguments_bytes"] = byte_count(arguments).into();
    fields["result_bytes"] = byte_count(result).into();
}

fn byte_count(value: &Value) -> usize {
    if value.is_null() {
        return 0;
    }
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

pub(super) fn prepare(fields: &mut Map<String, Value>, enabled: bool) -> Result<(), Error> {
    let enabled = enabled && fields.get("content_free") != Some(&Value::Bool(true));
    let mut payloads = Vec::new();
    for key in FIELDS {
        if let Some(mut value) = fields.remove(key)
            && enabled
        {
            redact(&mut value);
            if matches!(key, "task" | "answer") {
                redact_links(&mut value);
            }
            let original_bytes = serde_json::to_vec(&value).map_err(|_| Error::Trace)?.len();
            if original_bytes > CAP {
                value = json!({"truncated":true,"original_bytes":original_bytes});
            }
            payloads.push((key.to_owned(), value));
        }
    }
    if payloads.len() > 2 {
        return Err(Error::Trace);
    }
    fields.extend(payloads);
    Ok(())
}

/// A hand-off or its spoken answer can repeat a signed stream URL outside
/// the tool call. Keep the surrounding words, never the host, path or query.
fn redact_links(value: &mut Value) {
    match value {
        Value::Object(fields) => fields.values_mut().for_each(redact_links),
        Value::Array(values) => values.iter_mut().for_each(redact_links),
        Value::String(text) if text.contains("://") => {
            let mut safe = String::new();
            for part in text.split_inclusive(char::is_whitespace) {
                if let Some(at) = part
                    .as_bytes()
                    .windows(8)
                    .position(|prefix| prefix.eq_ignore_ascii_case(b"https://"))
                {
                    safe.push_str(&part[..at]);
                    safe.push_str("[redacted]");
                    safe.push_str(&part[part.trim_end().len()..]);
                } else {
                    safe.push_str(part);
                }
            }
            *text = safe;
        }
        _ => {}
    }
}

fn sensitive(key: &str) -> bool {
    let key: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect();
    matches!(
        key.as_str(),
        "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "apikey"
            | "key"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "password"
            | "secret"
            | "clientsecret"
            | "credential"
            | "credentials"
            | "account"
            | "accountid"
            | "chatgptaccountid"
            | "installation"
            | "installationid"
            | "installid"
    )
}

fn redact(value: &mut Value) {
    if let Some(placeholder) = image_placeholder(value) {
        *value = placeholder;
        return;
    }
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if sensitive(key) {
                    *value = json!("[redacted]");
                } else {
                    redact(value);
                }
            }
        }
        Value::Array(values) => values.iter_mut().for_each(redact),
        Value::String(text) => *text = redact_text(text),
        _ => {}
    }
}

/// The image items of a tool result as placeholders, in order; never a frame.
pub(super) fn images(items: &Value) -> Vec<Value> {
    let Some(items) = items.as_array() else {
        return Vec::new();
    };
    items.iter().filter_map(image_placeholder).collect()
}

/// No frame reaches a trace: an image item (an MCP `image` block or a model
/// `inputImage`) keeps only its kind, media type and decoded byte length.
fn image_placeholder(value: &Value) -> Option<Value> {
    let fields = value.as_object()?;
    let kind = fields.get("type")?.as_str()?;
    let (media_type, encoded) = match kind {
        "inputImage" | "input_image" => {
            let url = fields.get("imageUrl").or_else(|| fields.get("image_url"))?.as_str()?;
            data_url(url)?
        }
        "image" => (
            fields.get("mimeType").and_then(Value::as_str).unwrap_or("unknown"),
            fields.get("data")?.as_str()?,
        ),
        _ => return None,
    };
    Some(json!({"type":kind,"media_type":media_label(media_type),"bytes":decoded_len(encoded)}))
}

/// The media type and base64 text of a `data:<type>;base64,<data>` URL.
fn data_url(text: &str) -> Option<(&str, &str)> {
    let (media_type, encoded) = text.strip_prefix("data:")?.split_once(";base64,")?;
    Some((media_type, encoded))
}

fn media_label(media_type: &str) -> &str {
    let safe = media_type.len() <= 64
        && media_type
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/.+-".contains(&byte));
    if safe { media_type } else { "unknown" }
}

fn decoded_len(encoded: &str) -> usize {
    let padding = encoded.bytes().rev().take_while(|byte| *byte == b'=').count();
    (encoded.len() / 4 * 3 + (encoded.len() % 4).saturating_sub(1)).saturating_sub(padding.min(2))
}

fn redact_text(text: &str) -> String {
    if let Some((media_type, encoded)) = data_url(text) {
        return format!("[image {} {} bytes]", media_label(media_type), decoded_len(encoded));
    }
    // Tool content often nests JSON inside a text content item. Preserve public
    // strings exactly unless redaction actually changes the embedded value.
    if let Ok(mut value) = serde_json::from_str::<Value>(text)
        && !value.is_string()
    {
        let before = value.clone();
        redact(&mut value);
        if value != before {
            return value.to_string();
        }
    }
    let mut bearer = false;
    text.split_inclusive(|c: char| !(c.is_ascii_alphanumeric() || "_.-/+=".contains(c)))
        .map(|part| {
            let token = part.trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || "_.-/+=".contains(c)));
            let suffix = &part[token.len()..];
            let credential = bearer && !token.is_empty();
            if !token.is_empty() {
                bearer = token.eq_ignore_ascii_case("bearer");
            }
            // Periods delimit JWT segments, but can also surround a token in prose.
            let candidate = token.trim_matches('.');
            if jwt(candidate) {
                let prefix = &token[..token.len() - token.trim_start_matches('.').len()];
                let punctuation = &token[prefix.len() + candidate.len()..];
                format!("{prefix}[redacted]{punctuation}{suffix}")
            } else if credential || token.starts_with("sk-") {
                format!("[redacted]{suffix}")
            } else {
                part.to_owned()
            }
        })
        .collect()
}

fn jwt(token: &str) -> bool {
    let parts: Vec<_> = token.split('.').collect();
    parts.len() == 3 && parts[0].starts_with("eyJ") && parts.iter().all(|part| !part.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_links_in_the_handoff_are_removed_before_any_tool_receipt() {
        let link = "HTTPS://media.example.com/stream?sig=private"; // lint-rules: allow-literal inert handoff fixture
        let mut fields = Map::from_iter([
            ("task".into(), json!({"text":[format!("Play {link} here")]})),
            ("answer".into(), json!(format!("Opening {link}"))),
        ]);
        prepare(&mut fields, true).unwrap();
        assert_eq!(fields["task"], json!({"text":["Play [redacted] here"]}));
        assert_eq!(fields["answer"], "Opening [redacted]");
    }

    #[test]
    fn delegation_trace_redacts_recursive_credentials_and_preserves_public_content() {
        let mut value = json!({"query":"synthetic-query-7", "url":"http://127.0.0.1/synthetic-source",
            "result":"synthetic-result-7", "nested":[{"Authorization":"synthetic-auth",
            "account_id":"synthetic-account", "installationId":"synthetic-install"}],
            "text":"Bearer synthetic-bearer eyJfixture.payload.signature",
            "content":"{\"token\":\"synthetic-token\",\"text\":\"synthetic-result-7\"}"});
        redact(&mut value);
        assert_eq!(
            value,
            json!({"query":"synthetic-query-7", "url":"http://127.0.0.1/synthetic-source",
            "result":"synthetic-result-7", "nested":[{"Authorization":"[redacted]",
            "account_id":"[redacted]", "installationId":"[redacted]"}],
            "text":"Bearer [redacted] [redacted]",
            "content":"{\"text\":\"synthetic-result-7\",\"token\":\"[redacted]\"}"})
        );
    }

    #[test]
    fn delegation_trace_writer_redacts_jwt_at_punctuation_boundaries() {
        use crate::bridge_trace::Trace;
        let root = tempfile::tempdir().unwrap();
        let secret = "eyJfixture.payload.signature";
        let input = [("", ""), ("", "."), ("", "..."), ("(", ")."), ("...", "., next")]
            .map(|(prefix, suffix)| format!("Token: {prefix}{secret}{suffix}"))
            .join("\n");
        let expected = json!({"text":input.replace(secret, "[redacted]")});
        for enabled in [true, false] {
            let path = root.path().join(enabled.to_string());
            let mut trace = Trace::open(&path, "api_key").unwrap();
            if !enabled {
                trace = trace.with_payloads(false);
            }
            for (event, field) in [
                ("delegation.created", "task"),
                ("delegation.tool", "request"),
                ("delegation.tool", "response"),
                ("delegation.resolved", "answer"),
            ] {
                trace
                    .record(event, Some("run-fixture"), json!({field:{"text":input}}))
                    .unwrap();
            }
            let text = std::fs::read_to_string(path).unwrap();
            assert!(!text.contains(secret));
            let mut rows = text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
            for field in FIELDS {
                let row = rows.next().unwrap();
                if enabled {
                    assert_eq!(row[field], expected);
                } else {
                    assert!(row.get(field).is_none());
                    assert!(!text.contains("Token:"));
                }
            }
            assert!(rows.next().is_none());
        }
    }

    /// T3: a snapshot's tool result and its model input keep no frame in the
    /// trace: only media type and decoded size remain.
    #[test]
    fn delegation_trace_keeps_no_image_data_only_media_type_and_size() {
        use crate::bridge_trace::Trace;
        let frame = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/";
        let mcp = json!([{"type":"text","text":"{\"status\":\"SUCCEEDED\"}"},
            {"type":"image","mimeType":"image/jpeg","data":frame}]);
        let model = json!({"contentItems":[{"type":"inputText","text":"{}"},
            {"type":"inputImage","imageUrl":format!("data:image/jpeg;base64,{frame}")}],"success":true});
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("trace");
        let mut trace = Trace::open(&path, "api_key").unwrap();
        trace
            .record(
                "delegation.tool",
                Some("run"),
                json!({"request":{"result":mcp},"response":model}),
            )
            .unwrap();
        trace
            .record(
                "delegation.tool",
                Some("run"),
                json!({"response":{"output":mcp.to_string(),"url":format!("data:image/png;base64,{frame}")}}),
            )
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(frame) && !text.contains("/9j/"), "{text}");
        let rows: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let placeholder = json!({"type":"image","media_type":"image/jpeg","bytes":90});
        assert_eq!(rows[0]["request"]["result"][1], placeholder);
        assert_eq!(rows[0]["request"]["result"][0]["text"], "{\"status\":\"SUCCEEDED\"}");
        assert_eq!(
            rows[0]["response"]["contentItems"][1],
            json!({"type":"inputImage","media_type":"image/jpeg","bytes":90})
        );
        let output: Value = serde_json::from_str(rows[1]["response"]["output"].as_str().unwrap()).unwrap();
        assert_eq!(output[1], placeholder);
        assert_eq!(rows[1]["response"]["url"], "[image image/png 90 bytes]");
    }

    #[test]
    fn delegation_trace_image_sizes_count_decoded_bytes() {
        for (encoded, bytes) in [("", 0), ("QQ", 1), ("QQ==", 1), ("QUI", 2), ("QUI=", 2), ("QUJD", 3)] {
            assert_eq!(decoded_len(encoded), bytes, "{encoded}");
        }
        assert_eq!(media_label("image/jpeg\"x"), "unknown");
    }

    #[test]
    fn delegation_trace_payload_cap_is_exact_valid_json_and_multibyte_safe() {
        for size in [CAP - 1, CAP, CAP + 1] {
            let text = format!("{}{}", "é".repeat((size - 2) / 2), "x".repeat((size - 2) % 2));
            let payload = json!(text);
            assert_eq!(serde_json::to_vec(&payload).unwrap().len(), size);
            let mut fields = json!({"request":payload,"response":payload})
                .as_object()
                .unwrap()
                .clone();
            prepare(&mut fields, true).unwrap();
            for key in ["request", "response"] {
                let expected = if size > CAP {
                    json!({"truncated":true,"original_bytes":size})
                } else {
                    payload.clone()
                };
                assert_eq!(fields[key], expected);
                assert!(serde_json::to_vec(&fields[key]).unwrap().len() <= CAP);
            }
        }
    }

    #[test]
    fn delegation_trace_disabled_removes_every_payload_and_keeps_metadata() {
        let mut fields = json!({"task":"task", "request":"query", "response":"result", "answer":"answer",
            "outcome":"completed", "tool_counts":{"mcp":1}})
        .as_object()
        .unwrap()
        .clone();
        prepare(&mut fields, false).unwrap();
        assert_eq!(
            Value::Object(fields),
            json!({"outcome":"completed","tool_counts":{"mcp":1}})
        );
    }

    #[test]
    fn delegation_trace_writer_round_trips_capped_payloads_and_opt_out_on_clones() {
        use crate::bridge_trace::Trace;
        let root = tempfile::tempdir().unwrap();
        for enabled in [true, false] {
            let path = root.path().join(enabled.to_string());
            let mut trace = Trace::open(&path, "api_key").unwrap().with_payloads(enabled);
            let payload = json!({"text":"é".repeat(CAP), "authorization":"synthetic-auth"});
            let mut redacted = payload.clone();
            redact(&mut redacted);
            let size = serde_json::to_vec(&redacted).unwrap().len();
            trace
                .clone()
                .record(
                    "delegation.tool",
                    Some("run"),
                    json!({"request":payload,"response":payload,"kind":"mcp","status":"completed"}),
                )
                .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let row: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(row["event"], "delegation.tool");
            assert_eq!(row["run_id"], "run");
            assert_eq!(row["provider_auth_mode"], "api_key");
            assert_eq!(row["kind"], "mcp");
            assert_eq!(row["status"], "completed");
            for key in ["request", "response"] {
                if enabled {
                    assert_eq!(row[key], json!({"truncated":true,"original_bytes":size}));
                } else {
                    assert!(row.get(key).is_none());
                }
            }
            assert!(!String::from_utf8(bytes.clone()).unwrap().contains("synthetic-auth"));
            assert_eq!(
                trace.record("run.started", None, json!({"text":"x".repeat(4096)})),
                Err(Error::Trace)
            );
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn delegation_trace_cap_measures_redacted_bytes_and_rejects_excess_payload_fields() {
        let mut fields = json!({"request":{"token":"x".repeat(CAP)}})
            .as_object()
            .unwrap()
            .clone();
        prepare(&mut fields, true).unwrap();
        assert_eq!(fields["request"], json!({"token":"[redacted]"}));
        let mut fields = json!({"task":null,"request":null,"response":null})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(prepare(&mut fields, true), Err(Error::Trace));
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("trace");
        let mut trace = crate::bridge_trace::Trace::open(&path, "api_key").unwrap();
        let fields = json!({"metadata":"x".repeat(4096), "response":"synthetic"});
        assert_eq!(trace.record("delegation.tool", None, fields), Err(Error::Trace));
        assert_eq!(std::fs::read(path).unwrap(), b"");
    }
}
