//! Authenticated, bounded loopback screen transport. LAN exposure requires W3 TLS.
mod camera;
mod camera_stream;
#[path = "caption/screen_caption.rs"]
mod caption;
mod emotes;
pub mod media;
mod packs;
mod screen_assets;
mod screen_core;
mod screen_http;
mod screen_listener;
mod screen_mouth;
mod screen_settings;
mod screen_stream;
mod screen_url;
mod screen_wifi;

pub use camera::{
    Camera, CameraCheck, CameraDescription, CaptureError, CaptureReport as CameraCapture, CheckFuture,
    FrameStream as CameraFrameStream, ImageHealth as CameraImage, Link as CameraLink, Refused as CameraRefused,
    Sample as CameraSample, StreamFrame as CameraFrame, StreamRequest as CameraStreamRequest,
};
pub use camera_stream::{Bytes, CameraStreams, IceServer, StreamAnswer, StreamConfig, StreamError, StreamFuture};
pub use caption::{CaptionSender, CaptionSent};
pub use emotes::{
    BUILTIN_NAMES as BUILTIN_EMOTES, Emote, EmoteArt, EmoteChanges, EmoteLibrary, Found as EmoteFound,
    KEPT_VERSIONS as EMOTE_VERSIONS, LibraryError as EmoteError, MAX_EMOTES, Refusal as EmoteRefusal,
    Skipped as EmoteSkipped, Summary as EmoteSummary, Written as EmoteWritten, rules as emote_rules,
};
pub use packs::PackSettings;
pub use packs::view::{DEFAULT as DEFAULT_PACK, PackCatalog};
pub use screen_http::stage::{EmotePart, LAYERS_MAX, StageEvent, StageLayer, StageLook, StageReport};
pub use screen_mouth::MouthSender;
pub use screen_settings::{
    ConnectionsRequest, PromptKind, SettingsOperation, SettingsReply, SettingsRequest, settings_channel,
};
pub use screen_stream::a2ui::{A2uiEncodeError, A2uiSender};
pub use screen_url::page_url;
pub use screen_wifi::WifiRelay;

use echo_contracts::secret::Secret;
use echo_screen_contract::{UiAction, UiState};
use screen_core::Core;
use std::{net::SocketAddr, sync::Arc};
use tokio::{
    net::TcpListener,
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
};

/// Fixed public diagnostics never contain a token, URL or presentation.
#[derive(Debug, thiserror::Error)]
pub enum ScreenServerError {
    #[error("screen bind must be loopback")]
    InvalidBind,
    #[error("screen pairing token must not be empty")]
    InvalidToken,
    #[error("screen page URL is invalid")]
    InvalidPageUrl,
    #[error("screen listener could not bind")]
    Bind,
    #[error("screen task failed")]
    Task,
}

/// Owns listener lifetime; dropping it cancels the listener and all streams.
pub struct ScreenServer {
    pub bound_addr: SocketAddr,
    pub actions: mpsc::Receiver<UiAction>,
    /// The page's A2UI messages from `/a2ui/actions` (ADR 0044). Unread, they
    /// fill a bounded queue and the page is answered 503.
    pub a2ui_messages: mpsc::Receiver<echo_screen_contract::a2ui::ClientMessage>,
    /// What the page says its pack stage did, from `/_screen/stage`. Unread,
    /// they fill a bounded queue and the page is answered 503.
    pub stage_reports: mpsc::Receiver<StageReport>,
    publication_requests: mpsc::Sender<tokio::sync::oneshot::Sender<()>>,
    core: Arc<Mutex<Core>>,
    stop: watch::Sender<bool>,
    drain: watch::Sender<Option<tokio::time::Instant>>,
    listener: Option<JoinHandle<usize>>,
    tasks: Vec<JoinHandle<()>>,
    downloads_started: bool,
    pack_files: Arc<packs::Files>,
    media: Arc<std::sync::OnceLock<media::Providers>>,
    camera: Option<Camera>,
    emotes: emotes::Shelf,
}

/// Safe completion for one configured background download. No input URL or path.
pub struct PackInstallResult {
    pub installed: Option<String>,
    pub reason: Option<String>,
}

impl ScreenServer {
    /// Install the runtime's read-only media providers once.
    #[must_use]
    pub fn set_media(&self, providers: media::Providers) -> bool {
        self.media.set(providers).is_ok()
    }

    /// The camera exchange owned by this listener, if explicitly enabled.
    #[must_use]
    pub fn camera(&self) -> Option<Camera> {
        self.camera.clone()
    }

    /// Route gallery HTTPS requests to the local release peer in the T3 fixture.
    ///
    /// Set this before starting pack downloads. The peer uses the configured
    /// CA bundle and must be loopback.
    #[doc(hidden)]
    pub fn set_pack_gallery_test_peer(&mut self, peer: SocketAddr) -> bool {
        !self.downloads_started && peer.ip().is_loopback() && self.pack_files.gallery_peer.set(peer).is_ok()
    }

    /// Install configured pins serially outside the voice path. Listener lifetime
    /// owns cancellation and joins synchronous validation before shutdown returns.
    /// Failures retain existing installed directories and never stop the server.
    pub fn install_configured_packs(
        &mut self,
        home: std::path::PathBuf,
        ca: Option<std::path::PathBuf>,
        pins: Vec<(String, String)>,
    ) -> mpsc::Receiver<PackInstallResult> {
        let (send, receive) = mpsc::channel(4);
        if self.downloads_started {
            return receive;
        }
        self.downloads_started = true;
        let _ = self.pack_files.gallery.set(packs::gallery::Gallery::new(
            ca.clone(),
            self.pack_files.gallery_peer.get().copied(),
        ));
        let _ = self.pack_files.root.set(home.join("screens"));
        let (requests, inbox) = mpsc::channel(4);
        let _ = self.pack_files.requests.set(requests);
        self.tasks.push(tokio::spawn(packs::start(
            packs::Downloads { home, ca, pins },
            self.core.clone(),
            self.stop.subscribe(),
            self.drain.subscribe(),
            send,
            self.pack_files.clone(),
            inbox,
        )));
        receive
    }

    /// A handle that offers lip-sync batches to the streams that asked for
    /// them. It never waits and outlives no stream: after shutdown it sends
    /// to nobody.
    #[must_use]
    pub fn mouth(&self) -> MouthSender {
        MouthSender::new(self.core.clone())
    }

    /// A handle that offers captions to the streams that asked for them. It
    /// waits for the server's lock, never for a stream, and sends to nobody
    /// after shutdown.
    #[must_use]
    pub fn captions(&self) -> CaptionSender {
        CaptionSender::new(self.core.clone())
    }

    /// A handle that sends A2UI messages to the streams that asked for them
    /// and keeps the open surface for streams that open later.
    #[must_use]
    pub fn a2ui(&self) -> A2uiSender {
        A2uiSender::new(self.core.clone())
    }

    /// A handle that says which emotes the active pack draws.
    #[must_use]
    pub fn emotes(&self) -> EmoteArt {
        EmoteArt {
            core: self.core.clone(),
            shelf: self.emotes.clone(),
        }
    }

    /// Open the emote library under `<home>/emotes` (ADR 0054) once, and
    /// report the files it skipped as invalid. Until then a VRM pack draws
    /// only the built-ins and nothing can be saved.
    #[must_use]
    pub fn open_emotes(&self, home: &std::path::Path) -> Vec<EmoteSkipped> {
        self.emotes.open(&home.join("emotes"))
    }

    /// Acknowledge states admitted before this call through the existing pump.
    /// Success commits the current snapshot, not delivery to existing clients.
    ///
    /// # Errors
    /// Returns `Task` on deadline, shutdown or a closed pump.
    pub async fn flush(&self, deadline: tokio::time::Instant) -> Result<(), ScreenServerError> {
        let (send, receive) = tokio::sync::oneshot::channel();
        tokio::time::timeout_at(deadline, async {
            if *self.stop.borrow() {
                return Err(ScreenServerError::Task);
            }
            self.publication_requests
                .send(send)
                .await
                .map_err(|_| ScreenServerError::Task)?;
            receive.await.map_err(|_| ScreenServerError::Task)
        })
        .await
        .map_err(|_| ScreenServerError::Task)?
    }

    /// Show or hide the clock and date on every page, as the accepted settings
    /// say; a Settings save changes it again without a restart.
    pub async fn set_clock(&self, shown: bool) {
        self.core.lock().await.set_clock(shown);
    }

    /// Close active streams and bar future authorization before returning.
    /// Bytes already delivered to the operating system cannot be recalled.
    ///
    /// # Errors
    /// Reserved for task lifecycle failures.
    pub async fn revoke_pairing(&self) -> Result<(), ScreenServerError> {
        self.core.lock().await.revoke();
        Ok(())
    }

    /// Drain already-queued frames and join owned tasks. One 250 ms deadline
    /// bounds all connections together. Returns the number dropped at that bound.
    /// This delivery guarantee is separate from snapshot admission by `flush`.
    /// Dropping the server cancels immediately; revocation never drains.
    ///
    /// # Errors
    /// Returns `Task` when an owned task failed.
    pub async fn shutdown_gracefully(&mut self) -> Result<usize, ScreenServerError> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(250);
        self.core.lock().await.drain();
        self.drain.send_if_modified(|value| {
            if value.is_some() {
                return false;
            }
            *value = Some(deadline);
            true
        });
        self.join_tasks().await
    }

    /// Cancel immediately and join owned tasks without draining frames.
    ///
    /// # Errors
    /// Returns `Task` when an owned task failed.
    pub async fn shutdown(&mut self) -> Result<(), ScreenServerError> {
        self.stop.send_replace(true);
        self.join_tasks().await.map(|_| ())
    }

    async fn join_tasks(&mut self) -> Result<usize, ScreenServerError> {
        let dropped = if let Some(listener) = &mut self.listener {
            listener.await.map_err(|_| ScreenServerError::Task)?
        } else {
            0
        };
        self.listener.take();
        self.stop.send_replace(true);
        for task in self.tasks.drain(..) {
            task.await.map_err(|_| ScreenServerError::Task)?;
        }
        Ok(dropped)
    }
}

impl Drop for ScreenServer {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}

/// Start a loopback server consuming the caller's bounded state input.
/// The consumed token is replaced by a Secret-wrapped SHA-256 digest.
///
/// # Errors
/// Returns fixed diagnostics for invalid input or a failed bind, with no fallback.
pub async fn serve(
    bind: SocketAddr,
    pairing_token: Secret<String>,
    states: mpsc::Receiver<UiState>,
) -> Result<ScreenServer, ScreenServerError> {
    serve_with_settings(bind, pairing_token, states, None).await
}

/// Start the same server with an optional home-backed settings inbox.
/// Existing callers without an inbox retain identical assets and screen frames.
///
/// # Errors
/// Returns the same fixed input/bind diagnostics as `serve`.
pub async fn serve_with_settings(
    bind: SocketAddr,
    pairing_token: Secret<String>,
    states: mpsc::Receiver<UiState>,
    settings: Option<mpsc::Sender<SettingsRequest>>,
) -> Result<ScreenServer, ScreenServerError> {
    serve_with_camera(bind, pairing_token, states, settings, false).await
}

/// Start the screen listener and optionally enable its private native camera exchange.
///
/// # Errors
/// Returns the same fixed input/bind diagnostics as `serve`.
pub async fn serve_with_camera(
    bind: SocketAddr,
    pairing_token: Secret<String>,
    states: mpsc::Receiver<UiState>,
    settings: Option<mpsc::Sender<SettingsRequest>>,
    enable_camera: bool,
) -> Result<ScreenServer, ScreenServerError> {
    serve_with_wifi(bind, pairing_token, states, settings, enable_camera, None).await
}

/// Start the screen with a private same-origin Wi-Fi relay when configured.
///
/// # Errors
/// Returns the same fixed input/bind diagnostics as `serve`.
pub async fn serve_with_wifi(
    bind: SocketAddr,
    pairing_token: Secret<String>,
    states: mpsc::Receiver<UiState>,
    settings: Option<mpsc::Sender<SettingsRequest>>,
    enable_camera: bool,
    wifi: Option<WifiRelay>,
) -> Result<ScreenServer, ScreenServerError> {
    serve_with_camera_streams(bind, pairing_token, states, settings, enable_camera, wifi, None).await
}

fn admit(bind: SocketAddr, pairing_token: &Secret<String>) -> Result<(), ScreenServerError> {
    if !bind.ip().is_loopback() {
        return Err(ScreenServerError::InvalidBind);
    }
    if pairing_token.expose().is_empty() {
        return Err(ScreenServerError::InvalidToken);
    }
    Ok(())
}

/// Start the screen; `camera_streams` answers the page's `/camera-stream/...` routes (404 without).
///
/// # Errors
/// Returns the same fixed input/bind diagnostics as `serve`.
pub async fn serve_with_camera_streams(
    bind: SocketAddr,
    pairing_token: Secret<String>,
    states: mpsc::Receiver<UiState>,
    settings: Option<mpsc::Sender<SettingsRequest>>,
    enable_camera: bool,
    wifi: Option<WifiRelay>,
    camera_streams: Option<Arc<dyn CameraStreams>>,
) -> Result<ScreenServer, ScreenServerError> {
    admit(bind, &pairing_token)?;
    let core = Arc::new(Mutex::new(Core::new(&pairing_token)));
    drop(pairing_token);
    let listener = TcpListener::bind(bind).await.map_err(|_| ScreenServerError::Bind)?;
    let bound_addr = listener.local_addr().map_err(|_| ScreenServerError::Bind)?;
    let (actions_tx, actions) = mpsc::channel(32);
    let (a2ui_tx, a2ui_messages) = mpsc::channel(32);
    let (stage_tx, stage_reports) = mpsc::channel(screen_http::stage::CAPACITY);
    let (stop, stop_rx) = watch::channel(false);
    let (drain, drain_rx) = watch::channel(None);
    let pack_files = Arc::new(packs::Files::default());
    let media = Arc::new(std::sync::OnceLock::new());
    let camera = enable_camera.then(Camera::default);
    let emotes = emotes::Shelf::default();
    if let Some(host) = &settings {
        let _ = pack_files.settings.set(host.downgrade());
    }
    let app = screen_http::router(screen_http::HttpState {
        core: core.clone(),
        actions: actions_tx,
        a2ui: a2ui_tx,
        stage: stage_tx,
        stop: stop_rx.clone(),
        drain: drain_rx.clone(),
        origin: format!("http://{bound_addr}"),
        build: screen_assets::build_id(&screen_assets::startup_bundle()).into(),
        settings,
        packs: pack_files.clone(),
        camera: camera.clone(),
        camera_streams,
        wifi,
        emotes: emotes.clone(),
        media: media.clone(),
    });
    let listener_task = tokio::spawn(screen_listener::run(listener, app, stop_rx, drain_rx));
    let (publication_requests, requests) = mpsc::channel(32);
    let state_task = tokio::spawn(screen_core::pump(core.clone(), states, requests, stop.clone()));
    Ok(ScreenServer {
        bound_addr,
        actions,
        a2ui_messages,
        stage_reports,
        publication_requests,
        core,
        stop,
        drain,
        listener: Some(listener_task),
        tasks: vec![state_task],
        downloads_started: false,
        pack_files,
        media,
        camera,
        emotes,
    })
}

pub(crate) async fn cancelled(mut signal: watch::Receiver<bool>) {
    if !*signal.borrow() {
        let _ = signal.wait_for(|value| *value).await;
    }
}

pub(crate) async fn draining(mut signal: watch::Receiver<Option<tokio::time::Instant>>) {
    let _ = signal.wait_for(Option::is_some).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::Future, time::Duration};
    use tokio::time::Instant;

    fn offline(capacity: usize) -> (ScreenServer, mpsc::Receiver<tokio::sync::oneshot::Sender<()>>) {
        let (publication_requests, requests) = mpsc::channel(capacity);
        (
            ScreenServer {
                bound_addr: ([127, 0, 0, 1], 0).into(),
                actions: mpsc::channel(1).1,
                a2ui_messages: mpsc::channel(1).1,
                stage_reports: mpsc::channel(1).1,
                publication_requests,
                core: Arc::new(Mutex::new(Core::new(&Secret::new("synthetic-screen-pair".into())))),
                stop: watch::channel(false).0,
                drain: watch::channel(None).0,
                listener: None,
                tasks: vec![],
                downloads_started: false,
                pack_files: Arc::default(),
                media: Arc::default(),
                camera: None,
                emotes: emotes::Shelf::default(),
            },
            requests,
        )
    }

    #[tokio::test]
    async fn flush_success_requires_a_receipt() {
        let (server, mut requests) = offline(1);
        let flush = server.flush(Instant::now() + Duration::from_secs(5));
        tokio::pin!(flush);
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(flush.as_mut().poll(cx).is_pending())).await);
        requests.recv().await.unwrap().send(()).unwrap();
        assert!(flush.await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn flush_uses_one_deadline_for_admission_and_receipt() {
        let (server, mut requests) = offline(1);
        server
            .publication_requests
            .try_send(tokio::sync::oneshot::channel().0)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let flush = server.flush(deadline);
        tokio::pin!(flush);
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(flush.as_mut().poll(cx).is_pending())).await);
        tokio::time::advance(Duration::from_secs(4)).await;
        drop(requests.recv().await.unwrap());
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(flush.as_mut().poll(cx).is_pending())).await);
        let _held = requests.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(matches!(flush.await, Err(ScreenServerError::Task)));
        assert_eq!(Instant::now(), deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn flush_handles_saturation_closure_stop_and_cancelled_receipt() {
        let (server, mut requests) = offline(1);
        server
            .publication_requests
            .try_send(tokio::sync::oneshot::channel().0)
            .unwrap();
        assert!(server.flush(Instant::now() + Duration::from_secs(5)).await.is_err());
        drop(requests.recv().await.unwrap());
        let flush = server.flush(Instant::now() + Duration::from_secs(5));
        tokio::pin!(flush);
        assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(flush.as_mut().poll(cx).is_pending())).await);
        drop(requests.recv().await.unwrap());
        assert!(flush.await.is_err());
        drop(requests);
        assert!(server.flush(Instant::now() + Duration::from_secs(5)).await.is_err());
        server.stop.send_replace(true);
        assert!(server.flush(Instant::now() + Duration::from_secs(5)).await.is_err());
    }
}
