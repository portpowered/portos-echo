//! The screen's Port OS interfaces, `media-player`, `generative-ui` and
//! `facial-expression`. Playback goes through the screen's audio player.
//! Other commands run the voice agent's own path: A2UI goes through
//! `screen_render` and `screen_close` (`A2ui::call_tool`), a face through
//! `show_emotion` (`Faces::call`), so a command leaves the trace rows and page
//! messages a voice turn would. A surface command is answered by
//! `get-surface-response`, `get-components` by `get-components-response` from
//! the screen's own catalogs, a face by an attribute report of `expression`,
//! a refusal by `error-dispatch` (its message is a `field` pointer and what is
//! wrong there, where the check knows them); a face a command showed reports
//! `NEUTRAL` when it ends.
#[path = "field.rs"]
mod field;

use super::commands::refusal;
use crate::bridge_a2ui::{self, A2ui};
use echo_agent_api::ToolResult;
use echo_bridge_world::faces::Faces;
use echo_contracts::endpoint::{
    FrameHeader, Reply, Report,
    capability::{Configuration, RouteInterface},
    media,
    screen::{
        self, CATALOG_VERSION, CloseSurface, ComponentDescriptor, Components, ECHO_DISPLAY, Expression,
        ExpressionState, FACIAL_EXPRESSION, FacialExpressionConfiguration, GENERATIVE_UI, GetSurface,
        MAX_PAYLOAD_BYTES, ShowExpression, Surface, SurfaceItems,
    },
};
use echo_screen_contract::a2ui::{BASIC_CATALOG_ID, Catalog, ECHO_CATALOG_ID, component::NAMES};
use futures_util::Stream;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

/// The screen owners the endpoint drives; none on a headless bridge.
#[derive(Clone)]
pub struct ScreenCommands {
    a2ui: Option<A2ui>,
    faces: Option<Faces>,
    /// The surface the last accepted command named, with its sequence.
    sequence: Arc<Mutex<Option<(String, u64)>>>,
    /// Until when the face a `show-expression` put up shows.
    face: Arc<watch::Sender<Option<Instant>>>,
}

impl Default for ScreenCommands {
    fn default() -> Self {
        Self::new(None, None)
    }
}

/// A command carried out.
enum Answer {
    Surface(Surface),
    Components(Components),
    Expression(Expression),
    Playback(media::Playback),
}

impl ScreenCommands {
    #[must_use]
    pub fn new(a2ui: Option<A2ui>, faces: Option<Faces>) -> Self {
        Self {
            a2ui,
            faces,
            sequence: Arc::default(),
            face: Arc::new(watch::channel(None).0),
        }
    }

    pub(super) fn playback(&self) -> Option<watch::Receiver<media::Playback>> {
        self.a2ui.as_ref()?.playback()
    }

    /// The command's name, when it is one of these interfaces' commands.
    pub(super) fn name(header: &FrameHeader) -> Option<&'static str> {
        match (header.interface(), header.name.as_str()) {
            (Some(GENERATIVE_UI), screen::SHOW_SURFACE) => Some(screen::SHOW_SURFACE),
            (Some(GENERATIVE_UI), screen::UPDATE_SURFACE) => Some(screen::UPDATE_SURFACE),
            (Some(GENERATIVE_UI), screen::CLOSE_SURFACE) => Some(screen::CLOSE_SURFACE),
            (Some(GENERATIVE_UI), screen::GET_SURFACE) => Some(screen::GET_SURFACE),
            (Some(GENERATIVE_UI), screen::GET_COMPONENTS) => Some(screen::GET_COMPONENTS),
            (Some(FACIAL_EXPRESSION), screen::SHOW_EXPRESSION) => Some(screen::SHOW_EXPRESSION),
            (Some(media::INTERFACE), name) => media::COMMANDS.into_iter().find(|command| *command == name),
            _ => None,
        }
    }

    /// Carry out one command `name` returned a name for: its report and audit code.
    pub(super) async fn reply(&self, name: &str, body: Value, request_id: &str) -> (Report, &'static str) {
        let answer = match name {
            screen::SHOW_SURFACE => self.render(&body, true).await,
            screen::UPDATE_SURFACE => self.render(&body, false).await,
            screen::CLOSE_SURFACE => self.close(&body).await,
            screen::GET_SURFACE => self.get(&body).await,
            screen::GET_COMPONENTS => self.components(&body),
            screen::SHOW_EXPRESSION => self.expression(&body).await,
            name if media::COMMANDS.contains(&name) => match &self.a2ui {
                Some(screen) => screen.audio_command(name, body).await.map(Answer::Playback),
                None => Err(refusal("NOT_READY")),
            },
            _ => Err(refusal("UNSUPPORTED_COMMAND")),
        };
        match answer {
            Ok(Answer::Surface(surface)) => (Report::reply(request_id, Reply::Surface(Box::new(surface))), "OK"),
            Ok(Answer::Components(components)) => {
                (Report::reply(request_id, Reply::Components(Box::new(components))), "OK")
            }
            Ok(Answer::Expression(value)) => {
                let report = Report {
                    sampled_at_ms: super::transport::wall_ms(),
                    request_id: Some(request_id.into()),
                    expression: Some(ExpressionState { value }),
                    ..Report::default()
                };
                (report, "OK")
            }
            Ok(Answer::Playback(playback)) => {
                let report = Report {
                    sampled_at_ms: super::transport::wall_ms(),
                    request_id: Some(request_id.into()),
                    playback: Some(playback),
                    ..Report::default()
                };
                (report, "OK")
            }
            Err(reply) => {
                let code = reply.code();
                (Report::reply(request_id, reply), code)
            }
        }
    }

    /// The screen's route interfaces with their configurations, none headless.
    /// Port OS refuses a face the route does not list, so the faces are the
    /// ones the active pack draws now, and `NEUTRAL`.
    pub(super) async fn capabilities(&self) -> Vec<RouteInterface> {
        let ui = self.a2ui.as_ref().map(|a2ui| {
            let configuration = Configuration::GenerativeUi(generative_ui(a2ui.maps_offered()).configuration());
            RouteInterface::new(GENERATIVE_UI, Some(configuration))
        });
        let mut faces = None;
        if let Some(art) = &self.faces {
            let mut supported_expressions = Vec::new();
            for expression in Expression::ALL {
                match expression.face() {
                    Some(name) if !art.draws(name).await => {}
                    _ => supported_expressions.push(expression),
                }
            }
            let configuration =
                Configuration::FacialExpression(FacialExpressionConfiguration { supported_expressions });
            faces = Some(RouteInterface::new(FACIAL_EXPRESSION, Some(configuration)));
        }
        let player = self.a2ui.as_ref().is_some_and(A2ui::has_player).then(media::interface);
        ui.into_iter().chain(faces).chain(player).collect()
    }

    /// Wakes each time the faces the screen draws change, so the route
    /// declares them again; none headless or for a fixed set.
    pub(super) async fn art_changes(&self) -> Option<echo_screen_server::EmoteChanges> {
        match &self.faces {
            Some(faces) => faces.art_changes().await,
            None => None,
        }
    }

    /// `NEUTRAL`, each time a face a command showed reaches its end.
    pub(super) fn timeouts(&self) -> impl Stream<Item = Report> + Send + 'static {
        let face = self.face.clone();
        futures_util::stream::unfold(self.face.subscribe(), move |mut shown| {
            let face = face.clone();
            async move {
                loop {
                    let until = *shown.borrow_and_update();
                    let Some(until) = until else {
                        shown.changed().await.ok()?;
                        continue;
                    };
                    tokio::select! {
                        changed = shown.changed() => changed.ok()?,
                        () = tokio::time::sleep_until(until) => {
                            face.send_if_modified(|held| held.take_if(|held| *held == until).is_some());
                            return Some((neutral(), shown));
                        }
                    }
                }
            }
        })
    }

    async fn render(&self, body: &Value, create: bool) -> Result<Answer, Reply> {
        let a2ui = self.a2ui.as_ref().ok_or_else(|| refusal("NOT_READY"))?;
        let items = SurfaceItems::deserialize(body).map_err(|_| Reply::invalid(field::body(body, field::SURFACE)))?;
        let kinds: &[&str] = if create {
            &screen::SHOW_KINDS
        } else {
            &screen::UPDATE_KINDS
        };
        field::admitted(&items, kinds, create).map_err(|(at, why)| Reply::invalid_because(Some(at), why))?;
        let args = json!({ "messages": items.a2ui });
        refused(a2ui.call_tool(bridge_a2ui::RENDER, &args).await, &items.a2ui)?;
        self.step(&items.surface_id, create);
        Ok(Answer::Surface(self.surface(a2ui).await))
    }

    async fn close(&self, body: &Value) -> Result<Answer, Reply> {
        let a2ui = self.a2ui.as_ref().ok_or_else(|| refusal("NOT_READY"))?;
        let close = CloseSurface::deserialize(body).map_err(|_| Reply::invalid(field::body(body, field::CLOSE)))?;
        if !screen::valid_surface_id(&close.surface_id) {
            return Err(Reply::invalid(Some("/surfaceId".into())));
        }
        let args = json!({ "surface_id": close.surface_id });
        refused(a2ui.call_tool(bridge_a2ui::CLOSE, &args).await, &[])?;
        self.step(&close.surface_id, false);
        Ok(Answer::Surface(Surface {
            sequence: self.sequence_of(&close.surface_id),
            surface_id: Some(close.surface_id),
            visible: false,
            components: Vec::new(),
            data_model: None,
            display: ECHO_DISPLAY,
            time_zone: None,
        }))
    }

    /// Every component this screen renders, with its full descriptor; the
    /// body is an object with no fields.
    fn components(&self, body: &Value) -> Result<Answer, Reply> {
        let a2ui = self.a2ui.as_ref().ok_or_else(|| refusal("NOT_READY"))?;
        if !body.as_object().is_some_and(serde_json::Map::is_empty) {
            return Err(Reply::invalid(field::body(body, field::COMPONENTS)));
        }
        Ok(Answer::Components(generative_ui(a2ui.maps_offered())))
    }

    async fn get(&self, body: &Value) -> Result<Answer, Reply> {
        let a2ui = self.a2ui.as_ref().ok_or_else(|| refusal("NOT_READY"))?;
        let get = GetSurface::deserialize(body).map_err(|_| Reply::invalid(field::body(body, field::GET)))?;
        let surface = self.surface(a2ui).await;
        if get.surface_id.is_some() && get.surface_id != surface.surface_id {
            return Err(refusal("NOT_FOUND"));
        }
        Ok(Answer::Surface(surface))
    }

    /// The surface on screen now, or none (`surfaceId` null, sequence 0).
    async fn surface(&self, a2ui: &A2ui) -> Surface {
        let shown = a2ui.shown().await;
        Surface {
            sequence: shown.as_ref().map_or(0, |shown| self.sequence_of(&shown.id)),
            visible: shown.is_some(),
            components: shown.as_ref().map_or_default(|shown| shown.components.clone()),
            data_model: shown.as_ref().map(|shown| shown.model.clone()),
            surface_id: shown.map(|shown| shown.id),
            display: ECHO_DISPLAY,
            time_zone: None,
        }
    }

    async fn expression(&self, body: &Value) -> Result<Answer, Reply> {
        let faces = self.faces.as_ref().ok_or_else(|| refusal("NOT_READY"))?;
        let show =
            ShowExpression::deserialize(body).map_err(|_| Reply::invalid(field::body(body, field::EXPRESSION)))?;
        let Some(name) = show.expression.face() else {
            if !faces.clear() {
                return Err(refusal("NOT_READY"));
            }
            self.face.send_replace(None);
            return Ok(Answer::Expression(Expression::Neutral));
        };
        let mut args = json!({ "name": name });
        if let Some(duration) = show.duration_ms {
            args["duration_ms"] = json!(duration);
        }
        let result = faces.call(&args).await;
        face_refused(&result)?;
        let shown = Duration::from_millis(result.content["duration_ms"].as_u64().unwrap_or_default());
        self.face.send_replace(Instant::now().checked_add(shown));
        Ok(Answer::Expression(show.expression))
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

fn neutral() -> Report {
    Report {
        expression: Some(ExpressionState {
            value: Expression::Neutral,
        }),
        ..Report::default()
    }
}

/// A screen tool's refusal as the command's error.
fn refused(result: Option<ToolResult>, items: &[Value]) -> Result<(), Reply> {
    match result {
        Some(result) if !result.is_error => Ok(()),
        Some(result) => Err(match result.content["error"].as_str().unwrap_or_default() {
            "no_surface" | "unknown_surface" => refusal("NOT_FOUND"),
            code => Reply::invalid_because(
                field::renderer(result.content["at"].as_str(), items),
                &field::reason(code, result.content["detail"].as_str().unwrap_or_default()),
            ),
        }),
        None => Err(refusal("NOT_READY")),
    }
}

/// `show_emotion`'s refusal or skip as the command's error.
fn face_refused(result: &ToolResult) -> Result<(), Reply> {
    if result.is_error {
        return Err(match result.content["error"].as_str() {
            Some("screen_unavailable") => refusal("NOT_READY"),
            _ => Reply::invalid(None),
        });
    }
    match result.content["reason"].as_str() {
        Some("no_art") => Err(refusal("NOT_SUPPORTED")),
        Some("screen_busy") => Err(refusal("BUSY")),
        _ => Ok(()),
    }
}

/// The screen's components, generated from its catalogs: the
/// `get-components-response` body, and (by name) the route configuration.
pub(super) fn generative_ui(map: bool) -> Components {
    Components {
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
        ("CameraStream", _) => "Echo catalog: live video from a camera, by its Port OS endpoint id.",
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
