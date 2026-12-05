//! The screen's Port OS interfaces, `generative-ui` 1.0 and `expression` 1.0
//! (wire names in `echo_contracts::endpoint::screen`). Every command runs the
//! voice agent's own path: A2UI goes through `screen_render` and
//! `screen_close` (`A2ui::call_tool`), a face through `show_emotion`
//! (`Faces::call`), so a command leaves the trace rows and page messages a
//! voice turn would. A command is answered by one `ack`, the
//! `getSurfaceResponse`, or a reason-code `error`.
use super::commands::{invalid, refusal};
use crate::{
    bridge_a2ui::{self, A2ui},
    bridge_voice::Faces,
};
use echo_agent_api::ToolResult;
use echo_contracts::endpoint::{
    FrameHeader, Reply, Report,
    screen::{
        self, Ack, CATALOG_VERSION, CloseSurface, ComponentDescriptor, ECHO_DISPLAY, EXPRESSION, Expression,
        ExpressionRegistration, GENERATIVE_UI, GenerativeUiRegistration, GetSurface, GetSurfaceResponse,
        MAX_PAYLOAD_BYTES, ShowExpression, SurfaceItems,
    },
};
use echo_screen_contract::a2ui::{BASIC_CATALOG_ID, Catalog, ECHO_CATALOG_ID, component::NAMES};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, PoisonError};

/// The screen owners the endpoint drives; none on a headless bridge.
#[derive(Clone, Default)]
pub(crate) struct ScreenCommands {
    a2ui: Option<A2ui>,
    faces: Option<Faces>,
    /// The surface the last accepted command named, with its sequence.
    sequence: Arc<Mutex<Option<(String, u64)>>>,
}

impl ScreenCommands {
    pub(crate) fn new(a2ui: Option<A2ui>, faces: Option<Faces>) -> Self {
        Self {
            a2ui,
            faces,
            sequence: Arc::default(),
        }
    }

    /// The command's name, when it is one of these interfaces' commands.
    pub(super) fn name(header: &FrameHeader) -> Option<&'static str> {
        match (header.interface(), header.name.as_str()) {
            (Some(GENERATIVE_UI), screen::SHOW_SURFACE) => Some(screen::SHOW_SURFACE),
            (Some(GENERATIVE_UI), screen::UPDATE_SURFACE) => Some(screen::UPDATE_SURFACE),
            (Some(GENERATIVE_UI), screen::CLOSE_SURFACE) => Some(screen::CLOSE_SURFACE),
            (Some(GENERATIVE_UI), screen::GET_SURFACE) => Some(screen::GET_SURFACE),
            (Some(EXPRESSION), screen::SHOW_EXPRESSION) => Some(screen::SHOW_EXPRESSION),
            _ => None,
        }
    }

    /// Carry out one command `name` returned a name for.
    pub(super) async fn reply(&self, name: &str, body: Value) -> Reply {
        match name {
            screen::SHOW_SURFACE => self.render(body, &screen::SHOW_KINDS, true).await,
            screen::UPDATE_SURFACE => self.render(body, &screen::UPDATE_KINDS, false).await,
            screen::CLOSE_SURFACE => self.close(body).await,
            screen::GET_SURFACE => self.get(body).await,
            screen::SHOW_EXPRESSION => self.expression(body).await,
            _ => refusal("UNSUPPORTED_COMMAND"),
        }
    }

    /// The registration report: what this Echo's screen offers, or nothing headless.
    pub(super) fn registration(&self) -> Option<Report> {
        if self.a2ui.is_none() && self.faces.is_none() {
            return None;
        }
        Some(Report {
            generative_ui: self.a2ui.as_ref().map(|a2ui| registration(a2ui.maps_offered())),
            expression: self.faces.as_ref().map(|_| ExpressionRegistration {
                supported_expressions: Expression::ALL.to_vec(),
            }),
            ..Report::default()
        })
    }

    async fn render(&self, body: Value, kinds: &[&str], create: bool) -> Reply {
        let Some(a2ui) = &self.a2ui else {
            return refusal("NOT_READY");
        };
        let Ok(items) = serde_json::from_value::<SurfaceItems>(body) else {
            return invalid();
        };
        if !admitted(&items, kinds, create) {
            return invalid();
        }
        let args = json!({ "messages": items.a2ui });
        let reply = tool_reply(a2ui.call_tool(bridge_a2ui::RENDER, &args).await);
        if matches!(reply, Reply::Ack(_)) {
            self.step(&items.surface_id, create);
        }
        reply
    }

    async fn close(&self, body: Value) -> Reply {
        let Some(a2ui) = &self.a2ui else {
            return refusal("NOT_READY");
        };
        let Ok(close) = serde_json::from_value::<CloseSurface>(body) else {
            return invalid();
        };
        if !screen::valid_surface_id(&close.surface_id) {
            return invalid();
        }
        let args = json!({ "surface_id": close.surface_id });
        let reply = tool_reply(a2ui.call_tool(bridge_a2ui::CLOSE, &args).await);
        if matches!(reply, Reply::Ack(_)) {
            self.step(&close.surface_id, false);
        }
        reply
    }

    async fn get(&self, body: Value) -> Reply {
        let Some(a2ui) = &self.a2ui else {
            return refusal("NOT_READY");
        };
        let Ok(get) = serde_json::from_value::<GetSurface>(body) else {
            return invalid();
        };
        let shown = a2ui.shown().await;
        if let Some(asked) = &get.surface_id
            && shown.as_ref().is_none_or(|shown| &shown.id != asked)
        {
            return refusal("NOT_FOUND");
        }
        let response = match shown {
            Some(shown) => GetSurfaceResponse {
                sequence: self.sequence_of(&shown.id),
                surface_id: Some(shown.id),
                visible: true,
                components: shown.components,
                data_model: Some(shown.model),
                display: ECHO_DISPLAY,
                time_zone: None,
            },
            None => GetSurfaceResponse {
                surface_id: None,
                visible: false,
                sequence: 0,
                components: Vec::new(),
                data_model: None,
                display: ECHO_DISPLAY,
                time_zone: None,
            },
        };
        Reply::GetSurfaceResponse(response)
    }

    async fn expression(&self, body: Value) -> Reply {
        let Some(faces) = &self.faces else {
            return refusal("NOT_READY");
        };
        let Ok(show) = serde_json::from_value::<ShowExpression>(body) else {
            return invalid();
        };
        let mut args = json!({ "name": show.expression.face() });
        if let Some(duration) = show.duration_ms {
            args["duration_ms"] = json!(duration);
        }
        face_reply(&faces.call(&args).await)
    }

    /// A show starts the surface's sequence at 1; each later command adds one.
    fn step(&self, id: &str, create: bool) {
        let mut sequence = self.sequence.lock().unwrap_or_else(PoisonError::into_inner);
        match sequence.as_mut() {
            Some((held, next)) if !create && held == id => *next += 1,
            _ => *sequence = Some((id.to_owned(), 1)),
        }
    }

    fn sequence_of(&self, id: &str) -> u64 {
        let sequence = self.sequence.lock().unwrap_or_else(PoisonError::into_inner);
        sequence
            .as_ref()
            .filter(|(held, _)| held == id)
            .map_or(0, |(_, next)| *next)
    }
}

/// The items' shape before the renderer checks them: a valid id, the size
/// limit, one known kind per item and every item for `surfaceId`; a show
/// starts with its one `createSurface`.
fn admitted(items: &SurfaceItems, kinds: &[&str], create: bool) -> bool {
    if !screen::valid_surface_id(&items.surface_id) || items.a2ui.is_empty() {
        return false;
    }
    if serde_json::to_vec(&items.a2ui)
        .ok()
        .is_none_or(|bytes| bytes.len() > MAX_PAYLOAD_BYTES)
    {
        return false;
    }
    items.a2ui.iter().enumerate().all(|(index, item)| {
        kind(item).is_some_and(|kind| {
            kinds.contains(&kind)
                && (!create || (index == 0) == (kind == "createSurface"))
                && item[kind]["surfaceId"] == items.surface_id.as_str()
        })
    })
}

/// The one message kind of an A2UI 1.0 item.
fn kind(item: &Value) -> Option<&str> {
    let object = item.as_object()?;
    if object.get("version")? != CATALOG_VERSION {
        return None;
    }
    let mut kinds = object.keys().filter(|key| *key != "version");
    let kind = kinds.next()?;
    kinds.next().is_none().then_some(kind.as_str())
}

fn tool_reply(result: Option<ToolResult>) -> Reply {
    match result {
        Some(result) if !result.is_error => Reply::Ack(Ack {}),
        Some(result) => match result.content["error"].as_str() {
            Some("no_surface" | "unknown_surface") => refusal("NOT_FOUND"),
            _ => invalid(),
        },
        None => refusal("NOT_READY"),
    }
}

/// `show_emotion`'s result as the command's reply; a skipped face is refused.
fn face_reply(result: &ToolResult) -> Reply {
    if result.is_error {
        return match result.content["error"].as_str() {
            Some("screen_unavailable") => refusal("NOT_READY"),
            _ => invalid(),
        };
    }
    match result.content["reason"].as_str() {
        Some("no_art") => refusal("NOT_SUPPORTED"),
        Some("screen_busy") => refusal("BUSY"),
        _ => Reply::Ack(Ack {}),
    }
}

/// The generative-ui registration, generated from the screen's catalogs.
pub(super) fn registration(map: bool) -> GenerativeUiRegistration {
    GenerativeUiRegistration {
        catalog_version: CATALOG_VERSION,
        catalog_ids: vec![BASIC_CATALOG_ID, ECHO_CATALOG_ID],
        max_payload_bytes: MAX_PAYLOAD_BYTES,
        display: ECHO_DISPLAY,
        components: NAMES
            .iter()
            .filter(|(name, _)| map || *name != "Map")
            .map(|(name, catalog)| descriptor(name, *catalog))
            .collect(),
    }
}

/// A component's envelope schema; its own fields are the catalog's, so the
/// schema admits them (`additionalProperties`) and the Echo checks them.
fn descriptor(name: &'static str, catalog: Catalog) -> ComponentDescriptor {
    ComponentDescriptor {
        name,
        properties: json!({
            "type": "object",
            "properties": { "id": { "type": "string" }, "component": { "const": name } },
            "required": ["id", "component"],
            "additionalProperties": true,
        }),
        rendering: rendering(name, catalog),
    }
}

fn rendering(name: &str, catalog: Catalog) -> &'static str {
    match (name, catalog) {
        ("Gallery", _) => "Echo catalog: 1 to 24 https pictures, one at a time; voice and swipes move it.",
        ("Map", _) => "Echo catalog: a Google map with markers or a route; offered while a Maps key is set.",
        ("WebVideo", _) => "Echo catalog: a YouTube video by videoId in an embedded player.",
        (_, Catalog::Echo) => "Echo catalog component.",
        (_, Catalog::Basic) => {
            "A2UI basic catalog, drawn by the Echo's screen page at 960x600 CSS px for arm's length; \
             beside the face or on the whole screen (createSurface metadata.extensions.echo_placement)."
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
