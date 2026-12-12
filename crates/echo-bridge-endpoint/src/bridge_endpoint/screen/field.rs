//! Where an `INVALID_REQUEST` points: a JSON Pointer into the command body,
//! where the check knows it. Pointers name keys and indices, never values.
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

/// The items' shape before the renderer checks them: a valid id, the size
/// limit, one known kind per item and every item for `surfaceId`; a show
/// starts with its one `createSurface`. The error is where it fails.
pub(super) fn admitted(items: &SurfaceItems, kinds: &[&str], create: bool) -> Result<(), Option<String>> {
    if !screen::valid_surface_id(&items.surface_id) {
        return Err(Some("/surfaceId".into()));
    }
    let size = serde_json::to_vec(&items.a2ui).ok().map(|bytes| bytes.len());
    if items.a2ui.is_empty() || size.is_none_or(|size| size > MAX_PAYLOAD_BYTES) {
        return Err(Some("/a2ui".into()));
    }
    for (index, item) in items.a2ui.iter().enumerate() {
        let Some(kind) = kind(item) else {
            return Err(Some(format!("/a2ui/{index}")));
        };
        if !kinds.contains(&kind) || (create && (index == 0) != (kind == "createSurface")) {
            return Err(Some(format!("/a2ui/{index}/{}", escape(kind))));
        }
        if item[kind]["surfaceId"] != items.surface_id.as_str() {
            return Err(Some(format!("/a2ui/{index}/{kind}/surfaceId")));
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

/// One reference token (RFC 6901): `~` is `~0` and `/` is `~1`.
fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}
