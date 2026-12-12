//! The bridge's checks on what a `screen_render` batch would show, after the
//! contract's own (`echo_screen_contract::a2ui::validate`), which sees only
//! literals. They read each URL as the page would resolve it, through the
//! data model: a resolved media URL follows the same scheme and local path
//! rules as a literal, and a picture whose URL came
//! back in a connected service's result during this runner turn is never
//! shown (an email's inline image or tracking pixel).
use super::{store::Surface, tools::Refusal};
pub(crate) use crate::bridge_trace::Seen;
use echo_screen_contract::a2ui::{Kind, validate::local_media, values::Dynamic, values::DynamicString};
use serde_json::Value;

/// The reason a refused picture gives the model.
pub(super) const CONNECTOR_IMAGE: &str = "images from connected services are not shown";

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
