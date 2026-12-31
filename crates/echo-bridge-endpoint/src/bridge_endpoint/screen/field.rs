//! What an `INVALID_REQUEST` says: a JSON Pointer into the command body where
//! the check knows it, and what is wrong there. Pointers name keys and indices;
//! a reason also names component ids and names and expected types. Neither
//! holds the content a body shows.
use echo_contracts::endpoint::screen::{self, CATALOG_VERSION, Expression, MAX_PAYLOAD_BYTES, SurfaceItems};
use serde::Deserialize;
use serde_json::Value;

/// A body field: its name, whether it is required, and the check of its value.
pub(super) type Field = (&'static str, bool, fn(&Value) -> bool);

pub(super) const SURFACE: &[Field] = &[("surfaceId", true, Value::is_string), ("a2ui", true, Value::is_array)];
pub(super) const CLOSE: &[Field] = &[("surfaceId", true, Value::is_string)];
pub(super) const GET: &[Field] = &[("surfaceId", false, Value::is_string)];
pub(super) const COMPONENTS: &[Field] = &[];
pub(super) const EXPRESSION: &[Field] = &[
    ("expression", true, known_expression),
    ("durationMs", false, Value::is_u64),
];

fn known_expression(value: &Value) -> bool {
    Expression::deserialize(value).is_ok()
}

/// The first part of a body that did not decode: a key it does not take, or
/// a field missing or of the wrong type. A body that is no object has none.
pub(super) fn body(body: &Value, fields: &[Field]) -> Option<String> {
    let object = body.as_object()?;
    if let Some(unknown) = object.keys().find(|key| fields.iter().all(|(name, ..)| name != key)) {
        return Some(format!("/{}", escape(unknown)));
    }
    fields
        .iter()
        .find(|(name, required, check)| object.get(*name).map_or(*required, |value| !check(value)))
        .map(|(name, ..)| format!("/{name}"))
}

const ONE_KIND: &str =
    "an item is `version` \"1.0\" and exactly one of `createSurface`, `updateComponents` or `updateDataModel`";
const SHOW_ORDER: &str = "a show starts with its one `createSurface`; `updateComponents` and `updateDataModel` follow";
const UPDATE_ONLY: &str = "an update takes `updateComponents` and `updateDataModel` only";

/// The items' shape before the renderer checks them: a valid id, the size
/// limit, one known kind per item and every item for `surfaceId`; a show
/// starts with its one `createSurface`. The error is where it fails and why.
pub(super) fn admitted(items: &SurfaceItems, kinds: &[&str], create: bool) -> Result<(), (String, &'static str)> {
    if !screen::valid_surface_id(&items.surface_id) {
        return Err(("/surfaceId".into(), "not a valid surface id"));
    }
    let size = serde_json::to_vec(&items.a2ui).ok().map(|bytes| bytes.len());
    if items.a2ui.is_empty() || size.is_none_or(|size| size > MAX_PAYLOAD_BYTES) {
        return Err(("/a2ui".into(), "an empty list, or more than `maxPayloadBytes`"));
    }
    for (index, item) in items.a2ui.iter().enumerate() {
        let Some(kind) = kind(item) else {
            return Err((format!("/a2ui/{index}"), ONE_KIND));
        };
        if !kinds.contains(&kind) || (create && (index == 0) != (kind == "createSurface")) {
            let reason = if create { SHOW_ORDER } else { UPDATE_ONLY };
            return Err((format!("/a2ui/{index}/{}", escape(kind)), reason));
        }
        if item[kind]["surfaceId"] != items.surface_id.as_str() {
            return Err((
                format!("/a2ui/{index}/{kind}/surfaceId"),
                "not the command's `surfaceId`",
            ));
        }
    }
    Ok(())
}

/// The one message kind of an A2UI 1.0 item.
pub(super) fn kind(item: &Value) -> Option<&str> {
    let object = item.as_object()?;
    if object.get("version")? != CATALOG_VERSION {
        return None;
    }
    let mut kinds = object.keys().filter(|key| *key != "version");
    let kind = kinds.next()?;
    kinds.next().is_none().then_some(kind.as_str())
}

/// The renderer's `at` as a pointer: `messages[i]` is the item, a component
/// id is that component in the items. Anything else has no pointer.
pub(super) fn renderer(at: Option<&str>, items: &[Value]) -> Option<String> {
    let at = at?;
    if at == "messages" {
        return Some("/a2ui".into());
    }
    if let Some(index) = at.strip_prefix("messages[").and_then(|rest| rest.strip_suffix(']')) {
        return index.parse::<usize>().ok().map(|index| format!("/a2ui/{index}"));
    }
    items.iter().enumerate().find_map(|(index, item)| {
        let kind = kind(item)?;
        let components = item[kind]["components"].as_array()?;
        let position = components.iter().position(|component| component["id"] == at)?;
        Some(format!("/a2ui/{index}/{kind}/components/{position}"))
    })
}

/// Where serde starts to quote a value.
const QUOTES: [&str; 3] = ["invalid type: ", "invalid value: ", "unknown variant "];

/// The renderer's `detail` for its error `code`, without values from the body.
/// A refused function or catalog is quoted as written, which can be any text,
/// so only what follows it stays. Of serde's
/// `invalid type: string "Dinner", expected a boolean` it keeps
/// `invalid type: string, expected a boolean`.
pub(super) fn reason(code: &str, detail: &str) -> String {
    if matches!(code, "function" | "unknown_catalog") {
        let fixed = detail.rsplit_once("`: ").map_or("", |(_, fixed)| fixed);
        return format!("{code}: {fixed}");
    }
    let Some(start) = QUOTES
        .iter()
        .filter_map(|quote| detail.find(quote).map(|at| at + quote.len()))
        .min()
    else {
        return detail.into();
    };
    let (known, quoted) = detail.split_at(start);
    // The value may hold the same words, so the expectation is the last one.
    let end = quoted.rfind(", expected ").unwrap_or(quoted.len());
    let (value, expected) = quoted.split_at(end);
    let kind = value.split(['`', '"']).next().unwrap_or_default().trim_end();
    format!("{}{expected}", format!("{known}{kind}").trim_end())
}

/// One reference token (RFC 6901): `~` is `~0` and `/` is `~1`.
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    use super::reason;

    #[test]
    fn a_reason_keeps_keys_and_types_and_drops_values() {
        for (detail, kept) in [
            ("missing field `text`", "missing field `text`"),
            (
                "component `a`: unknown field `size`, expected `text` or `variant`",
                "component `a`: unknown field `size`, expected `text` or `variant`",
            ),
            (
                r#"component `a` (Text): invalid type: string "my \"secret\", expected x", expected a boolean"#,
                "component `a` (Text): invalid type: string, expected a boolean",
            ),
            (
                "invalid value: integer `4242`, expected u8",
                "invalid value: integer, expected u8",
            ),
            (
                "invalid type: null, expected a string",
                "invalid type: null, expected a string",
            ),
            (
                "unknown variant `secret, expected x`, expected one of `h1`, `h2`",
                "unknown variant, expected one of `h1`, `h2`",
            ),
            ("unknown variant `secret`, there are no variants", "unknown variant"),
            ("", ""),
        ] {
            assert_eq!(reason("decode", detail), kept, "{detail}");
        }
        for (code, detail, kept) in [
            (
                "function",
                "function at `f('Dinner`: x')`: the function is in neither catalog",
                "function: the function is in neither catalog",
            ),
            (
                "unknown_catalog",
                "unknown_catalog at `Dinner`: not registered",
                "unknown_catalog: not registered",
            ),
        ] {
            assert_eq!(reason(code, detail), kept, "{detail}");
        }
    }
}
