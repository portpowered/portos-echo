//! A2UI on the screen (ADR 0044): server messages go out as the named `a2ui`
//! event to streams that opted in with `a2ui=1`, and the page's messages come
//! back on `/a2ui/actions`. The server checks only the envelope; the bridge
//! owns the surface and decides what each message means.
use crate::screen_core::Core;
use axum::{
    Json,
    extract::{Query, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use echo_contracts::secret::Secret;
use echo_screen_contract::a2ui::{ClientMessage, OPT_IN, ServerMessage};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::Mutex;

/// `/events?...&a2ui=1` opts one stream in. Streams without it, such as an
/// older page, never receive the named `a2ui` event.
pub(crate) fn wanted(uri: &Uri) -> bool {
    Query::<Vec<(String, String)>>::try_from_uri(uri).is_ok_and(|Query(pairs)| {
        pairs
            .iter()
            .any(|(name, value)| (name.as_str(), value.as_str()) == OPT_IN)
    })
}

/// A message that could not be written as JSON. It carries no value.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("A2UI message could not be encoded")]
pub struct A2uiEncodeError;

#[derive(Clone)]
pub struct A2uiSender {
    core: Arc<Mutex<Core>>,
}

impl A2uiSender {
    pub(crate) fn new(core: Arc<Mutex<Core>>) -> Self {
        Self { core }
    }

    /// Send one message to every stream that asked for A2UI, and keep `replay`,
    /// the messages that rebuild the open surface (empty once it is deleted),
    /// for streams that open later. Returns how many streams took it; a
    /// stream too far behind is closed and rebuilds from the replay.
    ///
    /// # Errors
    /// Returns [`A2uiEncodeError`] when a message cannot be encoded; nothing is
    /// sent and the replay is unchanged.
    pub async fn send(&self, message: &ServerMessage, replay: &[ServerMessage]) -> Result<usize, A2uiEncodeError> {
        let wire = encode(message)?;
        let replay = replay.iter().map(encode).collect::<Result<Vec<_>, _>>()?;
        Ok(self.core.lock().await.send_a2ui(wire, replay))
    }

    /// Keep `replay` for streams that open later and send nothing: the page
    /// already shows the change, such as a gallery moved by touch.
    ///
    /// # Errors
    /// Returns [`A2uiEncodeError`] when a message cannot be encoded; the
    /// replay is unchanged.
    pub async fn keep(&self, replay: &[ServerMessage]) -> Result<(), A2uiEncodeError> {
        let replay = replay.iter().map(encode).collect::<Result<Vec<_>, _>>()?;
        self.core.lock().await.a2ui_replay = replay;
        Ok(())
    }

    /// Some open stream asked for A2UI messages.
    pub async fn wanted(&self) -> bool {
        self.core.lock().await.a2ui_wanted()
    }

    /// Offer `Map` to the page with this Google Maps key, or withdraw it with
    /// `None`. The key leaves the server only through `/a2ui/settings`.
    pub async fn offer_maps_key(&self, key: Option<Secret<String>>) {
        self.core.lock().await.maps_key = key;
    }
}

fn encode(message: &ServerMessage) -> Result<Arc<str>, A2uiEncodeError> {
    serde_json::to_string(message)
        .map(Arc::from)
        .map_err(|_| A2uiEncodeError)
}

/// The page's message, read from a `/a2ui/actions` body. Unknown kinds,
/// unknown fields and any version but 1.0 are refused.
pub(crate) fn read(bytes: &[u8]) -> Option<ClientMessage> {
    serde_json::from_slice(bytes).ok()
}

/// What the page needs to draw our catalog: the Maps key while `Map` is offered.
/// The path lives here, not in the contract: only this server and the page use it.
pub(crate) const SETTINGS_PATH: &str = "/a2ui/settings";

/// `GET /a2ui/settings?token=`: `{"maps_key": ...}` while maps are offered, else `{}`.
pub(crate) async fn settings(State(state): State<crate::screen_http::HttpState>, uri: Uri) -> Response {
    match settings_body(&*state.core.lock().await, &uri) {
        Ok(body) => Json(body).into_response(),
        Err(status) => status.into_response(),
    }
}

fn settings_body(core: &Core, uri: &Uri) -> Result<Value, StatusCode> {
    if !crate::screen_http::authorized(core, uri) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(core
        .maps_key
        .as_ref()
        .map_or_else(|| json!({}), |key| json!({ "maps_key": key.expose() })))
}

impl Core {
    /// Some open stream asked for A2UI messages.
    pub(crate) fn a2ui_wanted(&self) -> bool {
        self.accepting()
            && self
                .clients
                .iter()
                .any(|client| client.a2ui && !client.frames.is_closed())
    }

    /// Send one A2UI message to every stream that asked for them, and keep
    /// `replay` for the streams that open later. Unlike a lip-sync batch it is
    /// never skipped: a stream too far behind to take it is closed, and the
    /// page's reconnect rebuilds the surface from the replay. Returns the
    /// streams that took it.
    pub(crate) fn send_a2ui(&mut self, wire: Arc<str>, replay: Vec<Arc<str>>) -> usize {
        self.a2ui_replay = replay;
        if !self.accepting() {
            return 0;
        }
        let publication = super::Publication::A2ui(wire);
        let mut sent = 0;
        self.clients.retain(|client| {
            if !client.a2ui {
                return true;
            }
            let kept = client.frames.try_send(publication.clone()).is_ok();
            if kept {
                sent += 1;
            } else {
                client.cancel.send_replace(true);
            }
            kept
        });
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo_contracts::secret::Secret;
    use echo_screen_contract::a2ui::{CreateSurface, DeleteSurface};
    use tokio::sync::watch;

    fn create(id: &str) -> ServerMessage {
        ServerMessage::CreateSurface(CreateSurface {
            surface_id: id.into(),
            catalog_id: None,
            send_data_model: None,
            components: None,
            data_model: None,
            metadata: None,
        })
    }

    fn delete(id: &str) -> ServerMessage {
        ServerMessage::DeleteSurface(DeleteSurface { surface_id: id.into() })
    }

    #[test]
    fn only_an_exact_a2ui_flag_opts_a_stream_in() {
        for (uri, expected) in [
            ("/events?token=t&a2ui=1", true),
            ("/events?a2ui=1&token=t", true),
            ("/events?token=t", false),
            ("/events?token=t&a2ui=true", false),
            ("/events?token=t&a2ui", false),
        ] {
            assert_eq!(wanted(&uri.parse().unwrap()), expected, "{uri}");
        }
    }

    #[tokio::test]
    async fn only_opted_in_streams_receive_and_late_streams_replay_the_surface() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let sender = A2uiSender::new(core.clone());
        let mut plain = core.lock().await.attach(watch::channel(false).0).unwrap();
        assert!(!sender.wanted().await);
        let mut early = core
            .lock()
            .await
            .attach_streams(watch::channel(false).0, false, false, true)
            .unwrap();
        assert!(sender.wanted().await);
        let surface = create("s1");
        assert_eq!(sender.send(&surface, std::slice::from_ref(&surface)).await, Ok(1));
        let sent = early.frames.recv().await.unwrap();
        assert_eq!(sent.name(), Some("a2ui"));
        assert_eq!(serde_json::from_str::<ServerMessage>(&sent.data()).unwrap(), surface);
        assert!(plain.frames.try_recv().is_err());
        let mut late = core
            .lock()
            .await
            .attach_streams(watch::channel(false).0, false, false, true)
            .unwrap();
        let replayed = late.frames.recv().await.unwrap();
        assert_eq!(
            serde_json::from_str::<ServerMessage>(&replayed.data()).unwrap(),
            surface
        );
        assert_eq!(sender.send(&delete("s1"), &[]).await, Ok(2));
        let mut after = core
            .lock()
            .await
            .attach_streams(watch::channel(false).0, false, false, true)
            .unwrap();
        assert!(after.frames.try_recv().is_err(), "a deleted surface is not replayed");
    }

    #[tokio::test]
    async fn a_kept_replay_reaches_late_streams_and_sends_nothing() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let sender = A2uiSender::new(core.clone());
        let mut open = core
            .lock()
            .await
            .attach_streams(watch::channel(false).0, false, false, true)
            .unwrap();
        let first = create("s1");
        assert_eq!(sender.send(&first, std::slice::from_ref(&first)).await, Ok(1));
        assert!(open.frames.recv().await.is_some());
        let moved = create("s2");
        assert_eq!(sender.keep(std::slice::from_ref(&moved)).await, Ok(()));
        assert!(open.frames.try_recv().is_err(), "keeping sends nothing");
        let mut late = core
            .lock()
            .await
            .attach_streams(watch::channel(false).0, false, false, true)
            .unwrap();
        let replayed = late.frames.recv().await.unwrap();
        assert_eq!(serde_json::from_str::<ServerMessage>(&replayed.data()).unwrap(), moved);
    }

    #[tokio::test]
    async fn a_stream_too_far_behind_is_closed_not_skipped() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let sender = A2uiSender::new(core.clone());
        let (cancel, _) = watch::channel(false);
        let stalled = core.lock().await.attach_streams(cancel, false, false, true).unwrap();
        let surface = create("s1");
        for _ in 0..32 {
            assert_eq!(sender.send(&surface, &[]).await, Ok(1));
        }
        assert_eq!(sender.send(&surface, &[]).await, Ok(0));
        assert!(*stalled.cancelled.borrow());
        assert!(!sender.wanted().await);
    }

    #[tokio::test]
    async fn the_maps_key_reaches_only_a_paired_settings_request() {
        let core = Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into()))));
        let sender = A2uiSender::new(core.clone());
        let paired: Uri = "/a2ui/settings?token=synthetic-screen-pair".parse().unwrap();
        assert_eq!(settings_body(&*core.lock().await, &paired), Ok(json!({})));
        sender.offer_maps_key(Some(Secret::new("fake-maps-key".into()))).await;
        assert_eq!(
            settings_body(&*core.lock().await, &paired),
            Ok(json!({ "maps_key": "fake-maps-key" }))
        );
        for refused in [
            "/a2ui/settings",
            "/a2ui/settings?token=wrong",
            "/a2ui/settings?token=synthetic-screen-pair&token=synthetic-screen-pair",
        ] {
            let uri: Uri = refused.parse().unwrap();
            assert_eq!(
                settings_body(&*core.lock().await, &uri),
                Err(StatusCode::UNAUTHORIZED),
                "{refused}"
            );
        }
        sender.offer_maps_key(None).await;
        assert_eq!(settings_body(&*core.lock().await, &paired), Ok(json!({})));
    }

    #[test]
    fn the_page_message_is_read_strictly() {
        let action = br#"{"version":"1.0","action":{"name":"echo.close","surfaceId":"s1","sourceComponentId":"close","timestamp":"2026-11-21T09:41:00Z","context":{}}}"#;
        assert_eq!(read(action).map(|message| message.kind()), Some("action"));
        for refused in [
            &br#"{"version":"0.9","action":{"name":"echo.close","surfaceId":"s1","sourceComponentId":"close","timestamp":"t","context":{}}}"#[..],
            br#"{"version":"1.0","callAgentFunction":{}}"#,
            br#"{"version":"1.0","action":{"name":"x","surfaceId":"s1","sourceComponentId":"c","timestamp":"t","context":{},"extra":1}}"#,
            b"not json",
        ] {
            assert!(read(refused).is_none());
        }
    }
}
