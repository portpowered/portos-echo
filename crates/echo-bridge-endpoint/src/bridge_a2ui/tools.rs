//! The runner's screen tools (design 4.4, amended 2026-12-03: the Live model
//! has no function tools, so all three are dynamic tools of the runner).
//! `screen_render` checks a whole batch against the contract and the catalogs
//! before anything is sent; the first error goes back so the model can fix it.
use super::{A2ui, Reason, Seen, store::Store};
use echo_agent_api::{ToolResult, ToolSpec};
use echo_screen_contract::a2ui::{
    BASIC_CATALOG_ID, CallRendererFunction, ECHO_CATALOG_ID, ServerMessage,
    page::{MediaReason, MediaState},
    validate::{self, Offer},
    values::FunctionCall,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

pub const RENDER: &str = "screen_render";
pub const CLOSE: &str = "screen_close";
pub const CONTROL: &str = "screen_control";
pub const MAPS_ROUTE: &str = "maps_route";
pub const CAMERA_FRAME: &str = "screen_camera_frame";
/// Reserved for the bridge: no MCP tool may take one of these names.
pub const NAMES: [&str; 5] = [RENDER, CLOSE, CONTROL, MAPS_ROUTE, CAMERA_FRAME];
const MESSAGES_MAX: usize = 16;
const ACTIONS: [&str; 7] = ["next", "previous", "close", "pause", "play", "scroll_down", "scroll_up"];

static CALLS: AtomicU64 = AtomicU64::new(0);

/// A refused call: a code and where, never a value. `detail` goes to the model, and to a
/// remote assistant without what it quotes from the body.
pub(super) struct Refusal {
    pub(super) code: &'static str,
    pub(super) at: String,
    pub(super) detail: String,
}

impl Refusal {
    pub(super) fn new(code: &'static str, at: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code,
            at: at.into(),
            detail: detail.into(),
        }
    }
}

impl A2ui {
    fn control_actions(&self) -> Vec<&'static str> {
        let mut actions = ACTIONS.to_vec();
        if self.has_player() {
            actions.extend(["play_uri", "stop"]);
        }
        actions
    }

    fn control_schema(&self) -> Value {
        let mut properties = json!({"action":{"type":"string","enum":self.control_actions()}});
        if self.has_player() {
            properties["uri"] = json!({"type":"string","maxLength":8192});
            properties["title"] = json!({"type":"string","maxLength":256});
            properties["sourceType"] = json!({"type":"string","enum":["FILE","LIVE_STREAM"]});
            properties["offsetInMilliseconds"] = json!({"type":"integer","minimum":0,"maximum":i32::MAX});
        }
        json!({"type":"object","properties":properties,"required":["action"],"additionalProperties":false})
    }

    /// The screen tools, and `maps_route` while a Maps key is configured.
    #[must_use]
    pub fn specs(&self) -> Vec<ToolSpec> {
        let mut specs = vec![
            ToolSpec {
                name: RENDER.into(),
                description: "Show content on the Echo's 960x600 touch screen as A2UI 1.0 server messages \
                    (createSurface, updateComponents, updateDataModel, deleteSurface, callRendererFunction), \
                    applied in order. One surface at a time: a new createSurface replaces the open one. \
                    The screen has no keyboard and never opens links. A createSurface's \
                    metadata.extensions.echo_placement puts it in the side slot beside the face (\"side\"), \
                    on the whole screen (\"full\") or on the side while it fits (\"auto\", the default). \
                    Read the echo-screen skill with read_skill before the first render. Returns the surface id, or the first validation \
                    error to fix."
                    .into(),
                input_schema: json!({"type":"object","properties":{"messages":{"type":"array",
                    "minItems":1,"maxItems":MESSAGES_MAX,"items":{"type":"object"}}},
                    "required":["messages"],"additionalProperties":false}),
            },
            ToolSpec {
                name: CLOSE.into(),
                description: "Close the surface on the Echo's screen; the face returns.".into(),
                input_schema: json!({"type":"object","properties":{"surface_id":{"type":"string"}},
                    "additionalProperties":false}),
            },
            ToolSpec {
                name: CONTROL.into(),
                description: "Control what is on the Echo's screen. Use it whenever the user tells the \
                    screen or its video, pictures or map to stop, close, go away, turn off, pause, play, \
                    go on, go to the next or previous picture, or scroll: close for stop, close it, turn \
                    it off or enough; pause and play for its video or audio; next and previous for a \
                    Gallery; scroll_down and scroll_up move a long page by one screen (scroll down, \
                    next page, keep reading; scroll up, go back up). Returns the open surface's component and media state, or no_surface when nothing \
                    is open."
                    .to_owned() + if self.has_player() {
                        " For native audio use play_uri with a direct public HTTPS uri (MP3 or clear HLS), optional title and sourceType (FILE or LIVE_STREAM). Only files accept an offsetInMilliseconds. Use pause, play or stop without a URI to control it."
                    } else { "" },
                input_schema: self.control_schema(),
            },
        ];
        specs.extend(self.maps_offered().then(super::maps::spec));
        specs.extend(self.camera_offered().then(|| ToolSpec {
            name: CAMERA_FRAME.into(),
            description: "Look at the live camera view on the Echo's screen (a CameraStream): returns its newest frame as an image, or says why there is none and what to do instead."
                .into(),
            input_schema: json!({"type":"object","properties":{},"additionalProperties":false}),
        }));
        specs
    }

    /// Run one screen tool; `None` for a name that is not one of them.
    pub async fn call_tool(&self, name: &str, args: &Value) -> Option<ToolResult> {
        let outcome = match name {
            RENDER => self.render(args).await,
            CLOSE => self.close(args).await,
            CONTROL => self.control(args).await,
            MAPS_ROUTE => self.maps_route(args).await,
            CAMERA_FRAME => Ok(self.camera_frame().await),
            _ => return None,
        };
        Some(match outcome {
            Ok(content) => {
                self.trace("a2ui.tool", json!({ "name": name, "ok": true }));
                ToolResult {
                    content,
                    is_error: false,
                }
            }
            Err(refusal) => {
                self.trace(
                    "a2ui.tool",
                    json!({ "name": name, "ok": false, "error": { "code": refusal.code, "at": refusal.at } }),
                );
                ToolResult {
                    content: json!({ "error": refusal.code, "at": refusal.at, "detail": refusal.detail }),
                    is_error: true,
                }
            }
        })
    }

    async fn render(&self, args: &Value) -> Result<Value, Refusal> {
        let messages = read_messages(args)?;
        let mut store = self.inner.store.lock().await;
        check(
            &store,
            &messages,
            Offer {
                map: self.maps_offered(),
            },
            &self.inner.seen,
        )?;
        let mut pending: Option<(&'static str, String)> = None;
        let mut last = store.open().map(|open| open.id().to_owned());
        for message in &messages {
            if let ServerMessage::CreateSurface(_) = message {
                self.flush(&store, pending.take());
                self.hide_timer_surface(&store).await;
                self.delete(&mut store, None, Reason::Replaced).await;
            }
            if let ServerMessage::DeleteSurface(delete) = message {
                self.flush(&store, pending.take());
                self.delete(&mut store, Some(&delete.surface_id), Reason::Tool).await;
                last = None;
                continue;
            }
            store.apply(message);
            if let Some(id) = message
                .surface_id()
                .filter(|_| !matches!(message, ServerMessage::CallRendererFunction(_)))
            {
                let op = if matches!(message, ServerMessage::CreateSurface(_)) {
                    "created"
                } else {
                    "updated"
                };
                if pending.as_ref().is_none_or(|(_, open)| open != id) {
                    self.flush(&store, pending.replace((op, id.to_owned())));
                }
                last = Some(id.to_owned());
            }
            self.send(&store, message).await;
        }
        self.flush(&store, pending);
        self.inner.changed.notify_one();
        Ok(json!({ "surface_id": last }))
    }

    fn flush(&self, store: &Store, pending: Option<(&'static str, String)>) {
        if let Some((op, id)) = pending {
            self.surface_row(store, op, &id);
        }
    }

    async fn close(&self, args: &Value) -> Result<Value, Refusal> {
        let object = args
            .as_object()
            .ok_or_else(|| Refusal::new("arguments", CLOSE, "expected an object"))?;
        let id = match object.get("surface_id") {
            None => None,
            Some(Value::String(id)) => Some(id.as_str()),
            Some(_) => return Err(Refusal::new("arguments", "surface_id", "expected a string")),
        };
        let mut store = self.inner.store.lock().await;
        match self.delete(&mut store, id, Reason::Tool).await {
            Some(closed) => Ok(json!({ "closed": closed })),
            None => Err(Refusal::new("no_surface", CLOSE, "no such surface is open")),
        }
    }

    async fn control(&self, args: &Value) -> Result<Value, Refusal> {
        let actions = self.control_actions();
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .filter(|action| actions.contains(action))
            .ok_or_else(|| Refusal::new("arguments", "action", format!("one of {}", actions.join(", "))))?;
        if action != "play_uri" && args.as_object().is_some_and(|fields| fields.len() != 1) {
            return Err(Refusal::new(
                "arguments",
                "action",
                "Only play_uri accepts extra fields.",
            ));
        }
        self.trace("screen_control", json!({ "action": action }));
        if let Some(result) = self.control_audio(action, args).await {
            return result;
        }
        self.surface_control(action).await
    }

    async fn surface_control(&self, action: &str) -> Result<Value, Refusal> {
        let action = if action == "stop" { "close" } else { action };
        let mut store = self.inner.store.lock().await;
        let open = store
            .open_mut()
            .ok_or_else(|| Refusal::new("no_surface", CONTROL, "nothing is on the screen"))?;
        let now = tokio::time::Instant::now();
        open.touched = now;
        let id = open.id().to_owned();
        let component = open.kind();
        if action == "close" {
            self.delete(&mut store, Some(&id), Reason::Voice).await;
            return Ok(described(json!({ "closed": id }), component, None));
        }
        let (function, media) = match action {
            "next" | "previous" if !open.holds(&["Gallery"]) => {
                return Err(Refusal::new("no_gallery", CONTROL, "the screen shows no Gallery"));
            }
            "pause" | "play" if !open.plays() => {
                return Err(Refusal::new("no_media", CONTROL, "nothing on the screen plays"));
            }
            "next" => ("gallery.next", None),
            "previous" => ("gallery.previous", None),
            // The page scrolls the surface by its own height: one panel.
            "scroll_down" => ("surface.scrollDown", None),
            "scroll_up" => ("surface.scrollUp", None),
            "pause" => ("media.pause", Some(MediaState::Paused)),
            _ => ("media.play", Some(MediaState::Playing)),
        };
        if let Some(state) = media {
            open.media_changed(state, Some(MediaReason::Voice), now);
        }
        let media = open.plays().then(|| open.media().as_str());
        let message = ServerMessage::CallRendererFunction(CallRendererFunction {
            surface_id: Some(id.clone()),
            function_call_id: format!("echo-{}", CALLS.fetch_add(1, Ordering::Relaxed)),
            call_function: FunctionCall {
                call: function.into(),
                args: None,
                catalog_id: Some(ECHO_CATALOG_ID.into()),
            },
        });
        self.send(&store, &message).await;
        self.inner.changed.notify_one();
        Ok(described(
            json!({ "surface_id": id, "sent": function }),
            component,
            media,
        ))
    }
}

/// A `screen_control` answer with the surface's main component and, for
/// media, what it does now: names only, never values.
fn described(mut result: Value, component: Option<&str>, media: Option<&str>) -> Value {
    if let Some(component) = component {
        result["component"] = json!(component);
    }
    if let Some(media) = media {
        result["media"] = json!(media);
    }
    result
}

fn read_messages(args: &Value) -> Result<Vec<ServerMessage>, Refusal> {
    let list = args
        .get("messages")
        .and_then(Value::as_array)
        .filter(|list| (1..=MESSAGES_MAX).contains(&list.len()))
        .ok_or_else(|| Refusal::new("arguments", "messages", "1 to 16 A2UI server messages"))?;
    list.iter()
        .enumerate()
        .map(|(index, message)| {
            serde_json::from_value(message.clone())
                .map_err(|error| Refusal::new("decode", format!("messages[{index}]"), error.to_string()))
        })
        .collect()
}

/// Check the batch in order against the surface each message finds open,
/// and what each message would leave on screen (`super::validate`).
fn check(store: &Store, messages: &[ServerMessage], offer: Offer, seen: &Seen) -> Result<(), Refusal> {
    let mut shown = store.clone();
    let mut open = store
        .open()
        .map(|open| (open.id().to_owned(), open.catalog().map(str::to_owned)));
    for (index, message) in messages.iter().enumerate() {
        let at = format!("messages[{index}]");
        if super::wakes::reserved(message) {
            return Err(Refusal::new("arguments", at, "reserved bridge surface or component id"));
        }
        let surface = if let ServerMessage::CreateSurface(_) = message {
            None
        } else {
            let named = message.surface_id();
            match &open {
                Some((id, catalog)) if named.is_none_or(|named| named == id) => Some(catalog.as_deref()),
                _ => return Err(Refusal::new("unknown_surface", at, "no such surface is open")),
            }
        };
        validate::check(message, surface.flatten(), offer)
            .map_err(|invalid| Refusal::new(invalid.code.as_str(), invalid.at.clone(), invalid.to_string()))?;
        shown.apply(message);
        super::validate::surface(shown.open(), seen)?;
        match message {
            ServerMessage::CreateSurface(create) => {
                open = Some((create.surface_id.clone(), create.catalog_id.clone()));
            }
            ServerMessage::DeleteSurface(_) => open = None,
            _ => {}
        }
    }
    Ok(())
}

/// The agent's answer as a page, when no voice spoke it: after a long agent
/// turn the Live voice can stay silent through its retry (dev.71 to dev.73),
/// and the user still gets the answer this way. A `Text` per paragraph, on
/// the whole screen, through `screen_render` and its checks; at most as many
/// paragraphs as the `echo-screen` skill's page recipe shows blocks.
const PARAGRAPHS_MAX: usize = 40;

impl A2ui {
    /// Show `answer`, plain sentences, on the whole screen; true once shown.
    pub async fn show_answer(&self, answer: &str) -> bool {
        let messages = page(answer);
        self.call_tool(RENDER, &json!({ "messages": messages }))
            .await
            .is_some_and(|result| !result.is_error)
    }
}

fn page(answer: &str) -> Value {
    let paragraphs: Vec<&str> = answer
        .lines()
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty())
        .take(PARAGRAPHS_MAX)
        .collect();
    let ids: Vec<String> = (0..paragraphs.len()).map(|index| format!("p{index}")).collect();
    let mut components = vec![json!({"id": "root", "component": "Column", "children": ids})];
    components.extend(
        paragraphs
            .iter()
            .zip(&ids)
            .map(|(text, id)| json!({"id": id, "component": "Text", "text": text})),
    );
    json!([{"version": "1.0", "createSurface": {"surfaceId": "answer", "catalogId": BASIC_CATALOG_ID,
        "metadata": {"extensions": {"echo_placement": "full"}}, "components": components}}])
}
