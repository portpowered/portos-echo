//! The agent's answer by numbers for the trace, and a spoken version of it for
//! a silent voice's retry.
//!
//! Two agent-first voices stayed silent on the Echo (dev.57 and dev.59), the
//! second one again on its retry with the same items. Neither the answer's
//! length nor the turn's age repeated it (dev.68 rounds), so the trace keeps
//! the answer's shape, never its text, and the retry differs from the start.
use serde_json::{Value, json};

/// The spoken version's bound: answers of 1200 to 4200 characters spoke.
const PLAIN_MAX_BYTES: usize = 1_000;

/// Counts only: bytes, lines, markdown markers, links and non-ASCII characters.
pub(super) fn shape(answer: &str, truncated: bool) -> Value {
    let (mut headings, mut list_items, mut table_rows, mut fences) = (0, 0, 0, 0);
    for line in answer.lines().map(str::trim_start) {
        if line.starts_with('#') {
            headings += 1;
        } else if line.starts_with("```") || line.starts_with("~~~") {
            fences += 1;
        } else if line.starts_with('|') {
            table_rows += 1;
        } else if unlisted(line) != line {
            list_items += 1;
        }
    }
    json!({
        "bytes": answer.len(), "lines": answer.lines().count(), "headings": headings,
        "list_items": list_items, "table_rows": table_rows, "fences": fences,
        "urls": answer.split_whitespace().filter(|word| linked(word)).count(),
        "non_ascii": answer.chars().filter(|c| !c.is_ascii()).count(), "truncated": truncated,
    })
}

/// The answer as plain sentences: code blocks, rules and link targets go,
/// headings and list items lose their markers, a table row becomes its cells.
/// It ends at the last sentence under [`PLAIN_MAX_BYTES`].
pub(super) fn plain(answer: &str) -> String {
    let (mut out, mut code) = (String::new(), false);
    for line in answer.lines().map(str::trim) {
        if line.starts_with("```") || line.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code || line.chars().all(|c| "-*_=:| ".contains(c)) {
            continue;
        }
        let line = unlisted(line.trim_start_matches(['#', '>']).trim_start());
        let line = match line.strip_prefix('|') {
            Some(row) => row
                .split('|')
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            None => line.to_owned(),
        };
        let words = unlinked(&line).replace(['*', '`'], "");
        let words: Vec<&str> = words.split_whitespace().filter(|word| !linked(word)).collect();
        let Some(last) = words.last() else { continue };
        let end = if last.ends_with(['.', '!', '?', ':', ';', ',']) {
            " "
        } else {
            ". "
        };
        out.push_str(&words.join(" "));
        out.push_str(end);
    }
    sentences(out.trim_end())
}

fn sentences(text: &str) -> String {
    if text.len() <= PLAIN_MAX_BYTES {
        return text.to_owned();
    }
    let head = super::bounded_to(text, PLAIN_MAX_BYTES);
    match head.rfind(['.', '!', '?']) {
        Some(end) => head[..=end].to_owned(),
        None => format!("{}.", head.rsplit_once(' ').map_or(head, |(kept, _)| kept)),
    }
}

/// A list item's text without its `-`, `*`, `+` or `1.` marker.
fn unlisted(line: &str) -> &str {
    let digits = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = match digits.strip_prefix(['.', ')']) {
        Some(rest) if digits.len() < line.len() => rest,
        _ => line.strip_prefix(['-', '*', '+']).unwrap_or(line),
    };
    if rest.len() < line.len() && rest.starts_with(' ') {
        rest.trim_start()
    } else {
        line
    }
}

/// `[text](target)` as its text.
fn unlinked(line: &str) -> String {
    let (mut out, mut rest) = (String::new(), line);
    while let Some((before, after)) = rest.split_once('[') {
        let Some((text, tail)) = after.split_once("](") else {
            break;
        };
        let Some((_, tail)) = tail.split_once(')') else { break };
        out.push_str(before);
        out.push_str(text);
        rest = tail;
    }
    out + rest
}

fn linked(word: &str) -> bool {
    word.contains("://") || word.starts_with("www.")
}

/// What a voice start sends, as structure only (item 2, the sticky silent
/// voice: compare a start that spoke with ones that did not): the parameter
/// names, and for the prompt and each initial item its role, length and a
/// digest. The digest is std's `DefaultHasher` with its fixed keys: equal
/// text in one build gives an equal digest; it is no fingerprint across builds.
pub(super) fn start_shape(params: &Value) -> Value {
    let keys: Vec<&String> = params
        .as_object()
        .map(|params| params.keys().collect())
        .unwrap_or_default();
    let text = |text: &str| json!({"chars": text.chars().count(), "digest": digest(text)});
    let items: Vec<Value> = params["initialItems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| {
            let mut shape = text(item["text"].as_str().unwrap_or_default());
            shape["role"] = item["role"].as_str().filter(|role| role.len() <= 16).into();
            shape
        })
        .collect();
    json!({"keys": keys, "prompt": text(params["prompt"].as_str().unwrap_or_default()), "items": items})
}

fn digest(text: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:08x}", hasher.finish() >> 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_markdown_answer_is_counted_and_spoken_plain() {
        let answer = "# Plan\n\n1. Read [the doc](https://example.invalid/d).\n- **Two** items\n```\nlet x = 1;\n```\n| a | b |\n|---|---|\n| 1 | 2 |\nSee www.example.invalid \u{e9}"; // lint-rules: allow-literal inert answer text, never dialed
        let counts = json!({
            "bytes": answer.len(), "lines": 11, "headings": 1, "list_items": 2, "table_rows": 3,
            "fences": 2, "urls": 2, "non_ascii": 1, "truncated": true,
        });
        assert_eq!(shape(answer, true), counts);
        assert_eq!(plain(answer), "Plan. Read the doc. Two items. a, b. 1, 2. See \u{e9}.");
    }

    #[test]
    fn a_long_answer_ends_at_its_last_whole_sentence() {
        for (answer, end) in [("One more sentence here. ", "here."), ("word ", "word.")] {
            let spoken = plain(&answer.repeat(400));
            assert!(
                spoken.len() <= PLAIN_MAX_BYTES && spoken.len() > 900 && spoken.ends_with(end),
                "{spoken}"
            );
        }
    }

    /// A start's shape keeps names, roles, lengths and digests, never text.
    #[test]
    fn a_start_shape_keeps_structure_only() {
        let params = json!({"threadId": "t", "prompt": "synthetic prompt",
            "initialItems": [{"role": "user", "text": "synthetic words"}, {"role": "developer", "text": "synthetic words"}]});
        let shape = start_shape(&params);
        let items = shape["items"].as_array().unwrap();
        assert_eq!(shape["keys"], json!(["initialItems", "prompt", "threadId"]));
        assert_eq!(
            (&shape["prompt"]["chars"], &items[0]["role"], &items[1]["chars"]),
            (&json!(16), &json!("user"), &json!(15))
        );
        assert_eq!(items[0]["digest"], items[1]["digest"]);
        assert_ne!(items[0]["digest"], shape["prompt"]["digest"]);
        assert!(!shape.to_string().contains("synthetic"));
    }
}
