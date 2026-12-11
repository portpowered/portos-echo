//! The camera self-view (plan Task 13): whether and where the screen shows
//! its local camera preview, as `ScreenFrame.self_view`. The screen app opens
//! the camera for the preview itself; the bridge only says where it goes.
//!
//! Two sources turn it on: a `CameraView` component on the open surface, and
//! the runner's `show_self_view` tool. The surface's corner and size win while
//! it holds one. A mic mute or a shutter change clears both, and a full-screen
//! card that replaces the surface clears the tool's. Nothing comes back by
//! itself: a new render or call shows it again. The trace has the corner,
//! size and why, never a frame.
use super::{A2ui, Inner, store::Store, tools::Refusal};
use echo_camera::Shutter;
use echo_screen_contract::{
    Corner, SelfView, SelfViewSize,
    a2ui::{Kind, ServerMessage, page::Placement},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, PoisonError, Weak};
use tokio::{sync::watch, task::JoinHandle};

pub(crate) const SHOW_SELF_VIEW: &str = "show_self_view";

/// A fresh observation of the camera shutter (`CameraSource::shutter`).
pub(crate) type ShutterWatch = Arc<dyn Fn() -> watch::Receiver<Shutter> + Send + Sync>;

#[derive(Default)]
pub(super) struct State {
    camera: Option<ShutterWatch>,
    muted: bool,
    /// What `show_self_view` asked for.
    tool: Option<SelfView>,
    /// What the open surface's `CameraView` shows now.
    surface: Option<SelfView>,
    /// What the open surface's `CameraView` asks for, shown or not.
    asked: Option<SelfView>,
    /// Clears the self-view when the shutter changes while it shows.
    watcher: Option<JoinHandle<()>>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.abort();
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    visible: bool,
    #[serde(default)]
    corner: Option<Corner>,
    #[serde(default)]
    size: Option<SelfViewSize>,
}

pub(super) fn spec() -> echo_agent_api::ToolSpec {
    echo_agent_api::ToolSpec {
        name: SHOW_SELF_VIEW.into(),
        description: "Show the live camera view in a corner of the Echo's screen, over whatever it shows, or \
            take it down (visible false). Use it when the user asks to see the camera or themselves. The corner \
            defaults to bottom_right and the size to small (240x180; medium is 320x240). A mic mute or the \
            camera shutter takes it down. Returns what shows now, or no_camera, shuttered or muted."
            .into(),
        input_schema: json!({"type":"object","properties":{
            "visible":{"type":"boolean"},
            "corner":{"type":"string","enum":["top_left","top_right","bottom_left","bottom_right"]},
            "size":{"type":"string","enum":["small","medium"]}},
            "required":["visible"],"additionalProperties":false}),
    }
}

/// The first `CameraView` on the open surface, as a self-view.
fn camera_view(store: &Store) -> Option<SelfView> {
    store
        .open()?
        .components()
        .iter()
        .find_map(|component| match &component.kind {
            Kind::CameraView(view) => Some(SelfView {
                visible: true,
                corner: view.corner,
                size: view.size,
            }),
            _ => None,
        })
}

impl A2ui {
    /// What the screen should show as `self_view`; the screen owner sends it
    /// to the page with every frame.
    pub(crate) fn self_view(&self) -> watch::Receiver<Option<SelfView>> {
        self.inner.self_view.subscribe()
    }

    /// The camera the self-view shows; without one it never shows.
    pub(crate) fn attach_shutter(&self, camera: ShutterWatch) {
        self.self_view_change("camera", |state| state.camera = Some(camera));
    }

    /// The mic mute changed: a mute takes the self-view down.
    pub(crate) fn self_view_muted(&self, muted: bool) {
        self.self_view_change("mute", |state| {
            state.muted = muted;
            if muted {
                (state.tool, state.surface) = (None, None);
            }
        });
    }

    /// Follow the surface the page holds after `message`.
    pub(super) fn self_view_surface(&self, store: &Store, message: &ServerMessage) {
        let asked = camera_view(store);
        let created = matches!(message, ServerMessage::CreateSurface(_));
        let full = created && asked.is_none() && store.open().is_some_and(|open| open.placement() == Placement::Full);
        let reason = if full { "full_card" } else { "surface" };
        self.self_view_change(reason, |state| {
            if created {
                state.asked = None;
            }
            if full {
                state.tool = None;
            }
            if state.asked != asked {
                state.asked = asked;
                state.surface = asked.filter(|_| !state.muted);
            }
        });
    }

    pub(super) fn show_self_view(&self, args: &Value) -> Result<Value, Refusal> {
        let args: Args = serde_json::from_value(args.clone())
            .map_err(|error| Refusal::new("arguments", SHOW_SELF_VIEW, error.to_string()))?;
        let view = args.visible.then(|| SelfView {
            visible: true,
            corner: args.corner.unwrap_or(Corner::BottomRight),
            size: args.size.unwrap_or(SelfViewSize::Small),
        });
        let refused = self.self_view_change("tool", |state| {
            if view.is_none() {
                (state.tool, state.surface) = (None, None);
                return None;
            }
            if state.muted {
                return Some("muted");
            }
            state.tool = view;
            None
        });
        let shown = *self.inner.self_view.borrow();
        let refused = refused.or_else(|| match (view, shown) {
            (Some(_), None) if self.self_view_camera() => Some("shuttered"),
            (Some(_), None) => Some("no_camera"),
            _ => None,
        });
        match refused {
            Some(code) => Err(Refusal::new(code, SHOW_SELF_VIEW, "the camera view cannot show now")),
            None => Ok(json!({ "self_view": shown })),
        }
    }

    fn self_view_camera(&self) -> bool {
        let state = self
            .inner
            .self_view_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.camera.is_some()
    }

    /// Apply one change and publish what shows now. A self-view turns on only
    /// with a camera whose shutter is not closed, and is watched while it shows.
    fn self_view_change<T>(&self, reason: &str, change: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self
            .inner
            .self_view_state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let result = change(&mut state);
        let mut next = if state.muted {
            None
        } else {
            state.surface.or(state.tool)
        };
        let before = *self.inner.self_view.borrow();
        if next.is_some() && before.is_none() {
            let shutter = state.camera.as_ref().map(|camera| camera());
            match shutter.as_ref().map(|shutter| *shutter.borrow()) {
                None | Some(Shutter::Closed) => {
                    (state.tool, state.surface) = (None, None);
                    next = None;
                }
                Some(Shutter::Open) => {
                    let inner = Arc::downgrade(&self.inner);
                    state.watcher = shutter.map(|shutter| tokio::spawn(watch_shutter(inner, shutter)));
                }
                // An unreadable shutter cannot be followed; the lens is still
                // behind it, so the preview shows.
                Some(Shutter::Unknown) => {}
            }
        }
        if next.is_none()
            && let Some(watcher) = state.watcher.take()
        {
            watcher.abort();
        }
        drop(state);
        if next != before {
            self.inner.self_view.send_replace(next);
            let mut row = json!({ "visible": next.is_some(), "reason": reason });
            if let Some(view) = next {
                row["corner"] = json!(view.corner);
                row["size"] = json!(view.size);
            }
            self.trace("screen.self_view", row);
        }
        result
    }
}

/// Take the self-view down at the shutter's first change from open.
async fn watch_shutter(inner: Weak<Inner>, mut shutter: watch::Receiver<Shutter>) {
    loop {
        if shutter.changed().await.is_err() {
            return;
        }
        if *shutter.borrow() != Shutter::Open {
            break;
        }
    }
    if let Some(inner) = inner.upgrade() {
        A2ui { inner }.self_view_change("shutter", |state| {
            // This task is the watcher, and it ends here.
            drop(state.watcher.take());
            (state.tool, state.surface) = (None, None);
        });
    }
}
