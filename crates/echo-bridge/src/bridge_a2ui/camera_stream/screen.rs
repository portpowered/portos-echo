//! What the model knows of a shown `CameraStream`: which camera it is, the
//! voice's and the runner's notes, and `screen_camera_frame`'s answer.
use super::{PortosClient, Streams};
use crate::bridge_a2ui::{A2ui, store::Store};
use base64::{Engine, engine::general_purpose::STANDARD};
use echo_screen_contract::a2ui::{Kind, values::Dynamic};
use serde_json::{Value, json};
use std::sync::{Arc, PoisonError};
use tokio::time::Duration;

/// `screen_camera_frame` answers with a frame at most this old.
const FRESH: Duration = Duration::from_secs(10);
const LABEL: &str = "the camera";

/// A `CameraStream` of the open surface, and what the model calls it.
#[derive(Clone, Debug)]
pub(crate) struct Shown {
    pub(super) surface: String,
    pub(super) component: String,
    pub(crate) endpoint: String,
    pub(crate) label: String,
}

impl Shown {
    pub(super) fn same(&self, other: &Self) -> bool {
        (&self.surface, &self.component, &self.endpoint) == (&other.surface, &other.component, &other.endpoint)
    }
}

/// Every `CameraStream` the open surface holds, in component order.
pub(in crate::bridge_a2ui) fn shown(store: &Store) -> Vec<Shown> {
    let Some(open) = store.open() else {
        return Vec::new();
    };
    let model = Value::Object(open.model().clone());
    open.components()
        .iter()
        .filter_map(|component| match &component.kind {
            Kind::CameraStream(camera) => Some(Shown {
                surface: open.id().to_owned(),
                component: component.common.id.clone(),
                endpoint: camera.endpoint.clone(),
                label: match &camera.label {
                    Some(Dynamic::Literal(label)) => Some(label.clone()),
                    Some(Dynamic::Binding(binding)) => {
                        model.pointer(&binding.path).and_then(Value::as_str).map(str::to_owned)
                    }
                    _ => None,
                }
                .filter(|label| !label.trim().is_empty())
                .unwrap_or_else(|| LABEL.into()),
            }),
            _ => None,
        })
        .collect()
}

/// The voice's note while a `CameraStream` is shown: a question about what it
/// shows goes to the runner, even while this device's own camera streams.
pub(in crate::bridge_a2ui) fn voice_note(shown: &Shown) -> String {
    format!(
        "The screen shows the live view of {label}. A question about what it shows or sees is about that \
         camera: delegate it with the user's exact words. This holds even while this device's own camera \
         view reaches you: that view is not {label}.",
        label = shown.label
    )
}

/// The runner's note while a `CameraStream` is shown.
pub(in crate::bridge_a2ui) fn runner_note(shown: &Shown) -> String {
    format!(
        "The screen shows the live view of {label}, Port OS endpoint {endpoint}. For what it shows or sees, \
         call screen_camera_frame and answer from that frame, not from this device's camera. While its live \
         view is open, screen_camera_frame is the only way to look: never snapshot {endpoint} then.",
        label = shown.label,
        endpoint = shown.endpoint
    )
}

fn text(words: &str) -> Value {
    json!([{ "type": "text", "text": words }])
}

impl Streams {
    /// What `screen_camera_frame` answers about `shown`, and its outcome.
    pub(super) fn look(&self, shown: Option<&Shown>) -> (&'static str, Value) {
        let Some(shown) = shown else {
            return ("not_shown", text("No camera stream is on the screen."));
        };
        let live = {
            let state = self.state();
            let open = state
                .subscribers
                .values()
                .any(|sub| sub.shown.endpoint == shown.endpoint);
            open.then(|| state.endpoints.get(&shown.endpoint).map(|entry| entry.live.clone()))
                .flatten()
        };
        let Some(live) = live else {
            return (
                "no_stream",
                text(&format!(
                    "No live frame: no live view of {label} is open, so use snapshot/get-snapshot on {label}'s \
                     endpoint {endpoint}.",
                    label = shown.label,
                    endpoint = shown.endpoint
                )),
            );
        };
        let newest = live.tool.lock().unwrap_or_else(PoisonError::into_inner).newest(FRESH);
        let Some((jpeg, age)) = newest else {
            return (
                "no_frame",
                text(&format!(
                    "No live frame yet: the live view of {} is open but has sent no recent frame. Do not snapshot \
                     that camera while its live view is open; call screen_camera_frame again in a few seconds.",
                    shown.label
                )),
            );
        };
        let words = format!(
            "The newest frame of the live view of {}, {} s old.",
            shown.label,
            age.as_secs()
        );
        (
            "frame",
            json!([{ "type": "text", "text": words },
                { "type": "image", "mimeType": "image/jpeg", "data": STANDARD.encode(&jpeg) }]),
        )
    }
}

impl A2ui {
    /// Serve the page's camera streams from now on.
    #[must_use]
    pub(crate) fn with_camera(self, streams: Arc<Streams>) -> Self {
        streams.bind(&self.inner);
        let _ = self.inner.camera.set(streams);
        self
    }

    /// Give the camera streams the configured Port OS server.
    pub(crate) fn attach_portos(
        &self,
        config: &echo_config::BridgeConfig,
        grant: Option<Arc<crate::bridge_mcp::Grant>>,
        permissions: Option<crate::bridge_settings::portos_permissions::PortosPermissions>,
    ) {
        if let (Some(streams), Some(client)) = (self.inner.camera.get(), PortosClient::open(config, grant, permissions))
        {
            streams.attach_portos(Arc::new(client));
        }
    }

    /// The first `CameraStream` the open surface shows.
    pub(crate) async fn camera_shown(&self) -> Option<Shown> {
        shown(&*self.inner.store.lock().await).into_iter().next()
    }

    /// What the screen shows now, for the voice: with its note while the
    /// screen shows a camera's live view, so a question about what it sees
    /// goes to the runner.
    pub(crate) async fn screen_now_for_voice(&self) -> String {
        let now = self.screen_now().await;
        match self.camera_shown().await {
            Some(camera) => format!("{now}. {}", voice_note(&camera).trim_end_matches('.')),
            None => now,
        }
    }

    /// Whether `screen_camera_frame` is offered: the screen serves camera streams.
    pub(in crate::bridge_a2ui) fn camera_offered(&self) -> bool {
        self.inner.camera.get().is_some()
    }

    /// `screen_camera_frame`: the newest frame of the shown live view as an image.
    pub(in crate::bridge_a2ui) async fn camera_frame(&self) -> Value {
        let shown = self.camera_shown().await;
        let (outcome, content) = match self.inner.camera.get() {
            Some(streams) => streams.look(shown.as_ref()),
            None => ("not_shown", text("No camera stream is on the screen.")),
        };
        self.trace("camera_stream.frame_tool", json!({ "outcome": outcome }));
        content
    }

    /// The bridge stops: end the live view at Port OS.
    pub(crate) async fn end_camera_stream(&self) {
        if let Some(streams) = self.inner.camera.get() {
            streams.shutdown().await;
        }
    }

    /// The surface changed: follow it with the camera stream; `replaced`
    /// when a delete says why.
    pub(in crate::bridge_a2ui) fn camera_follow(&self, store: &Store, replaced: Option<bool>) {
        if let Some(streams) = self.inner.camera.get() {
            streams.follow(store, replaced);
        }
    }
}
