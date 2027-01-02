//! The bridge owns screen lifetime and publishes bounded activity updates.
use crate::bridge_presentation::Presentation;
use crate::bridge_settings::openai_account::Account;
use crate::{Error, bridge_a2ui::A2ui, bridge_input::loopback, bridge_trace::Trace};
use echo_bridge_world::bridge_pacing::reply_lips::Lips;
use echo_bridge_world::bridge_pacing::spoken::Spoken;
use echo_config::ScreenConfig;
use echo_contracts::secret::Secret;
use echo_screen_contract::{UiAction, UiState};
use echo_screen_server::ScreenServer;
use std::io::Read;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
pub(crate) mod approval;
pub(crate) use echo_bridge_world::bridge_presentation::failure_state;
pub(crate) use echo_bridge_world::bridge_screen::captions;
mod mute;
mod setup_actions;
mod voice_screen;
pub use voice_screen::VoiceScreen;

pub struct Screen {
    mute: Arc<Mutex<mute::Mute>>,
    server: Option<Arc<ScreenServer>>,
    actions: Option<tokio::task::JoinHandle<()>>,
    pack_results: Option<tokio::task::JoinHandle<()>>,
    stage: Option<tokio::task::JoinHandle<()>>,
    pub presentation: Presentation,
    pub(crate) approvals: approval::Approvals,
    a2ui: Option<A2ui>,
    a2ui_task: Option<tokio::task::JoinHandle<()>>,
}

impl Screen {
    /// The page's actions, for a test that observes them instead of the supervisor.
    ///
    /// # Errors
    /// The screen is headless, or its server is still shared.
    #[cfg(any(test, feature = "fake"))]
    pub fn release_observer(&mut self) -> Result<mpsc::Receiver<echo_screen_contract::UiAction>, Error> {
        // Signin never consumes actions. The listener router owns every sender;
        // it is destroyed only after the listener and connection tasks end.
        let server = self.server.as_mut().and_then(Arc::get_mut).ok_or(Error::Screen)?;
        Ok(std::mem::replace(&mut server.actions, mpsc::channel(1).1))
    }

    #[must_use]
    pub fn address(&self) -> Option<std::net::SocketAddr> {
        self.server.as_ref().map(|server| server.bound_addr)
    }

    pub fn set_media(
        &self,
        home: Option<&echo_config::BridgeConfig>,
        camera: Option<crate::bridge_endpoint::OwnCamera>,
    ) {
        if let Some(server) = &self.server {
            let files = home.and_then(|config| config.home.as_ref()).map(|home| {
                Arc::new(crate::media::MediaFiles::new(&home.dir)) as Arc<dyn echo_screen_server::media::MediaReader>
            });
            let camera_check = camera
                .clone()
                .map(|camera| Arc::new(camera) as Arc<dyn echo_screen_server::CameraCheck>);
            let camera = camera.map(|camera| Arc::new(camera) as Arc<dyn echo_screen_server::media::LatestFrame>);
            let _ = server.set_media(echo_screen_server::media::Providers {
                files,
                camera,
                camera_check,
            });
        }
    }

    /// Which emotes the served screen's active pack draws; none without a screen.
    pub(crate) fn emote_art(&self) -> Option<echo_screen_server::EmoteArt> {
        Some(self.server.as_ref()?.emotes())
    }

    /// The faces this screen's pack draws; a headless bridge is offered none.
    #[must_use]
    pub fn faces(&self, trace: &Trace) -> Option<echo_bridge_world::faces::Faces> {
        let art = echo_bridge_world::faces::Art::Pack(self.emote_art()?);
        Some(echo_bridge_world::faces::Faces::new(
            self.presentation.clone(),
            trace.clone(),
            art,
        ))
    }

    /// Captions of her speech on this screen; none with no screen or with captions off.
    #[must_use]
    pub fn captions(&self, config: Option<&ScreenConfig>, trace: &Trace) -> Option<captions::CaptionTask> {
        let config = config.filter(|config| config.captions)?;
        let sink = self.server.as_ref()?.captions();
        Some(captions::for_screen(sink, config, self.presentation.faces(), trace))
    }

    /// Lips that follow reply audio onto this screen; none without a screen.
    #[must_use]
    pub fn lips(&self, config: Option<&ScreenConfig>) -> Option<Lips> {
        let delay = std::time::Duration::from_millis(config?.mouth_delay_ms.into());
        let spoken = Spoken::new(self.server.as_ref()?.mouth(), self.presentation.clone());
        Some(Lips::new(Box::new(spoken), delay))
    }

    /// # Errors
    /// The screen server cannot bind its address.
    pub async fn bind(config: Option<&ScreenConfig>) -> Result<Self, Error> {
        Self::bind_with_settings(config, None).await
    }

    pub(crate) async fn bind_with_settings(
        config: Option<&ScreenConfig>,
        settings: Option<mpsc::Sender<echo_screen_server::SettingsRequest>>,
    ) -> Result<Self, Error> {
        Self::bind_for_runtime(config, settings, false, false).await
    }

    /// # Errors
    /// The screen server cannot bind its address.
    pub async fn bind_for_runtime(
        config: Option<&ScreenConfig>,
        settings: Option<mpsc::Sender<echo_screen_server::SettingsRequest>>,
        camera: bool,
        local_provider: bool,
    ) -> Result<Self, Error> {
        let Some(config) = config else {
            return Ok(Self {
                mute: Arc::default(),
                server: None,
                actions: None,
                pack_results: None,
                stage: None,
                presentation: Presentation::new(None),
                approvals: approval::Approvals::default(),
                a2ui: None,
                a2ui_task: None,
            });
        };
        let bind = loopback(&config.listen.to_string(), true)?;
        let file = std::fs::File::open(&config.pairing_token_file).map_err(|_| Error::Screen)?;
        let mut bytes = Vec::new();
        file.take(16_385).read_to_end(&mut bytes).map_err(|_| Error::Screen)?;
        if bytes.len() > 16_384 {
            return Err(Error::Screen);
        }
        let text = String::from_utf8(bytes).map_err(|_| Error::Screen)?;
        let token = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix('\n'))
            .unwrap_or(&text);
        if token.trim().is_empty() || token.chars().any(char::is_control) {
            return Err(Error::Screen);
        }
        let (states, input) = mpsc::channel(32);
        let wifi = crate::device_wifi::screen_socket(local_provider)
            .filter(|_| settings.is_some())
            .map(|path| crate::device_wifi::relay(Some(&path)));
        let streams = crate::bridge_a2ui::CameraStreams::new();
        let pages = Some(streams.clone() as Arc<dyn echo_screen_server::CameraStreams>);
        let token = Secret::new(token.into());
        let server = echo_screen_server::serve_with_camera_streams(bind, token, input, settings, camera, wifi, pages)
            .await
            .map_err(|_| Error::Screen)?;
        server.set_clock(config.clock).await;
        let a2ui = A2ui::new(server.a2ui(), config.surface_idle_seconds)
            .with_camera(streams)
            .with_player(server.player());
        let screen = Self {
            mute: Arc::default(),
            server: Some(Arc::new(server)),
            presentation: Presentation::new(Some(states.clone())),
            actions: None,
            pack_results: None,
            stage: None,
            approvals: approval::Approvals::default(),
            a2ui: Some(a2ui),
            a2ui_task: None,
        };
        Ok(screen)
    }

    /// A picture, video, map or other agent surface covers the face now.
    pub(crate) fn surface_open(&self) -> bool {
        self.a2ui.as_ref().is_some_and(A2ui::surface_open)
    }

    #[cfg(test)]
    pub(crate) fn set_a2ui(&mut self, a2ui: A2ui) {
        self.a2ui = Some(a2ui);
    }

    /// The agent surface (design 4.4); none without a screen.
    #[must_use]
    pub fn a2ui(&self) -> Option<A2ui> {
        self.a2ui.clone()
    }

    #[cfg(target_os = "android")]
    #[must_use]
    pub fn camera(&self) -> Option<echo_screen_server::Camera> {
        self.server.as_ref()?.camera()
    }

    pub fn download_packs(&mut self, config: Option<&echo_config::BridgeConfig>, trace: &Trace) {
        let Some(config) = config else {
            return;
        };
        let Some(home) = &config.home else {
            return;
        };
        let Some(server) = self.server.as_mut().and_then(Arc::get_mut) else {
            return;
        };
        // The emote library lives under the same home (ADR 0054); a file that
        // fails validation is skipped, never served, and traced here.
        for skipped in server.open_emotes(&home.dir) {
            let fields = serde_json::json!({"name": skipped.name, "version": skipped.version,
                "field": skipped.field, "reason": skipped.reason});
            let _ = trace.clone().record("emote.load_skipped", None, fields);
        }
        let pins = config
            .screen
            .packs
            .iter()
            .map(|p| (p.url.clone(), p.sha256.clone()))
            .collect();
        let mut results = server.install_configured_packs(home.dir.clone(), config.codex.ca_file.clone(), pins);
        let mut trace = trace.clone();
        self.pack_results = Some(tokio::spawn(async move {
            while let Some(result) = results.recv().await {
                let fields = serde_json::json!({"installed": result.installed, "reason": result.reason});
                if trace.record("screen.pack_download", None, fields).is_err() {
                    break;
                }
            }
        }));
    }

    /// Trace what the page says its pack stage did as `screen.stage` rows. The
    /// report's own `event` is the row's `stage`, so it cannot rename the row.
    pub fn trace_stage(&mut self, trace: &Trace) {
        let Some(server) = self.server.as_mut().and_then(Arc::get_mut) else {
            return;
        };
        let mut reports = std::mem::replace(&mut server.stage_reports, mpsc::channel(1).1);
        let mut trace = trace.clone();
        self.stage = Some(tokio::spawn(async move {
            while let Some(report) = reports.recv().await {
                let mut fields = serde_json::to_value(&report).unwrap_or_default();
                if let Some(fields) = fields.as_object_mut()
                    && let Some(event) = fields.remove("event")
                {
                    fields.insert("stage".into(), event);
                }
                if trace.record("screen.stage", None, fields).is_err() {
                    break;
                }
            }
        }));
    }

    /// # Errors
    /// The presentation is closed.
    pub fn publish(&self, state: UiState) -> Result<(), Error> {
        if self.muted()? && state != UiState::Muted {
            return Ok(());
        }
        self.presentation
            .publish(self.mute.lock().map_err(|_| Error::Screen)?.project(state))
    }

    /// A fresh user wake listens at once and ends a face still showing.
    ///
    /// # Errors
    /// The presentation is closed.
    pub fn wake(&self) -> Result<(), Error> {
        if self.muted()? {
            return Ok(());
        }
        self.presentation.wake()
    }

    /// # Errors
    /// The presentation is closed or the page did not confirm.
    pub async fn publish_confirmed(&self, state: UiState) -> Result<(), Error> {
        self.publish(state)?;
        self.flush().await
    }

    pub(crate) async fn flush(&self) -> Result<(), Error> {
        if let Some(server) = &self.server {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            server.flush(deadline).await.map_err(|_| Error::Screen)?;
        }
        Ok(())
    }

    /// # Errors
    /// The mute state's lock is poisoned.
    pub fn muted(&self) -> Result<bool, Error> {
        Ok(self.mute.lock().map_err(|_| Error::Screen)?.muted)
    }

    /// # Errors
    /// The mute state's lock is poisoned, or the trace refused the row.
    pub fn observe<R>(
        &self,
        event: &echo_link::LinkEvent<R>,
        trace: &mut crate::bridge_trace::Trace,
    ) -> Result<bool, Error> {
        let changed = self.mute.lock().map_err(|_| Error::Screen)?.event(event, trace)?;
        if changed {
            self.presentation.muted(self.muted()?)?;
        }
        self.muted()
    }

    /// # Errors
    /// The presentation is closed, or the trace refused the row.
    pub fn settings_warning(&self, warning: Option<&str>, trace: &mut crate::bridge_trace::Trace) -> Result<(), Error> {
        self.presentation.settings_warning(warning)?;
        if warning.is_some() {
            let event = if warning == Some(crate::bridge_settings::RESTART_FAILED) {
                "settings.restart_recovered"
            } else {
                "settings.ignored"
            };
            let fields = if event == "settings.ignored" {
                serde_json::json!({"reason":"invalid_config"})
            } else {
                serde_json::json!({})
            };
            trace.record(event, None, fields)?;
        }
        Ok(())
    }

    /// # Errors
    /// The presentation is closed.
    pub fn ready(&self) -> Result<(), Error> {
        if self.muted()? {
            return Ok(());
        }
        self.presentation.ready()
    }

    pub fn supervise_actions(
        &mut self,
        health: tokio::sync::watch::Receiver<crate::bridge_health::Links>,
        account: Option<Account>,
        grant: impl Fn() -> Option<Arc<crate::bridge_mcp::Grant>> + Send + 'static,
        mut trace: Trace,
    ) {
        let Some(server) = &mut self.server else {
            return;
        };
        let Some(owner) = Arc::get_mut(server) else {
            return;
        };
        let mut actions = std::mem::replace(&mut owner.actions, mpsc::channel(1).1);
        let a2ui_messages = std::mem::replace(&mut owner.a2ui_messages, mpsc::channel(1).1);
        if let Some(a2ui) = self.a2ui.clone() {
            self.a2ui_task = Some(tokio::spawn(a2ui.run(a2ui_messages)));
        }
        let Ok(mut drain) = publisher(server) else { return };
        let mute = self.mute.clone();
        let presentation = self.presentation.clone();
        let approvals = self.approvals.clone();
        self.actions = Some(tokio::spawn(async move {
            loop {
                let action = tokio::select! {
                    biased;
                    result = presentation.advance_emotion() => {
                        if result.is_err() { break; }
                        continue;
                    },
                    action = actions.recv() => { let Some(action) = action else { break; }; action },
                    () = async {
                        match &mut drain {
                            Some(drain) => drain.acknowledge().await,
                            None => std::future::pending().await,
                        }
                    } => continue,
                };
                if let Some(result) =
                    setup_actions::handle(&action, &presentation, account.as_ref(), &grant, &mut trace)
                {
                    if result.is_err() {
                        break;
                    }
                    continue;
                }
                let muted = mute.lock().map_or(true, |mute| mute.muted);
                if !muted && approvals.answer(&action).is_err() {
                    break;
                }
                let relink_required = health.borrow().relink_required;
                if recovery_action(&action, account.as_ref(), &presentation, muted, relink_required).is_err() {
                    break;
                }
            }
        }));
    }

    /// # Errors
    /// The screen server did not close cleanly.
    pub async fn close(&mut self) -> Result<(), Error> {
        self.close_with_mode(false).await.map(|_| ())
    }

    /// # Errors
    /// The screen server did not close cleanly.
    pub async fn close_gracefully(&mut self) -> Result<usize, Error> {
        self.close_with_mode(true).await
    }

    async fn close_with_mode(&mut self, graceful: bool) -> Result<usize, Error> {
        if let Some(task) = self.pack_results.take() {
            task.abort();
            let _ = task.await;
        }
        for task in [self.actions.take(), self.a2ui_task.take()].into_iter().flatten() {
            task.abort();
            let _ = task.await;
        }
        if let Some(a2ui) = &self.a2ui {
            a2ui.end_camera_stream().await;
        }
        let stage = self.stage.take();
        let closed = match self.server.take().map(Arc::try_unwrap) {
            None => Ok(0),
            Some(Err(_)) => Err(Error::Screen),
            Some(Ok(mut server)) if graceful => server.shutdown_gracefully().await.map_err(|_| Error::Screen),
            Some(Ok(mut server)) => server.shutdown().await.map_err(|_| Error::Screen).map(|()| 0),
        };
        // A closed server has dropped its report senders, so the task writes
        // what the page reported before closing and then ends.
        if let Some(task) = stage {
            if closed.is_err() {
                task.abort();
            }
            let _ = task.await;
        }
        closed
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        for task in [&self.pack_results, &self.stage, &self.actions, &self.a2ui_task]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }
}

fn publisher(server: &Arc<ScreenServer>) -> Result<Option<crate::clock_receipt::VoiceDrain>, Error> {
    let Some(clock) = crate::clock_receipt::Context::current() else {
        return Ok(None);
    };
    clock.screen(server)?;
    clock.publisher().inspect_err(|_| clock.failed()).map(Some)
}

fn recovery_action(
    action: &UiAction,
    account: Option<&Account>,
    presentation: &Presentation,
    muted: bool,
    relink_required: bool,
) -> Result<(), Error> {
    match (action, account) {
        (UiAction::CancelOpenAiSignin { attempt_id }, Some(account)) => {
            account.stop_recovery(attempt_id, false);
            Ok(())
        }
        (UiAction::RenewOpenAiSignin { attempt_id }, Some(account)) => {
            account.stop_recovery(attempt_id, true);
            Ok(())
        }
        (UiAction::CancelConnect { attempt_id }, _) => presentation.cancel_connect(attempt_id),
        (UiAction::Relink, Some(account)) if account.relink_start() => Ok(()),
        (UiAction::Relink, None) if muted => Ok(()),
        (UiAction::Relink, None) if relink_required => presentation.publish(failure_state(true)),
        (UiAction::Relink, _) => presentation.refresh(),
        (UiAction::Dismiss, _) if !muted => presentation.dismiss(),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
