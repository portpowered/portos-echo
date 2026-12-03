//! The runtime's screen around a voice run, for callers that drive
//! `bridge_voice::run` themselves, such as the full-stack caption test: the
//! same server, lip sync and captions the runtime binds, with nothing else.
use super::{Screen, captions};
use crate::{Error, bridge_trace::Trace};
use echo_config::ScreenConfig;
use echo_screen_contract::UiState;
use std::future::Future;

pub struct VoiceScreen {
    screen: Screen,
    config: ScreenConfig,
    trace: Trace,
}

impl VoiceScreen {
    /// # Errors
    /// The pairing token is unreadable or the listener cannot bind.
    pub async fn bind(config: ScreenConfig, trace: Trace) -> Result<Self, Error> {
        let screen = Screen::bind(Some(&config)).await?;
        Ok(Self { screen, config, trace })
    }

    #[must_use]
    pub fn address(&self) -> Option<std::net::SocketAddr> {
        self.screen.address()
    }

    /// # Errors
    /// The screen's state queue is closed or full.
    pub fn publish(&self, state: UiState) -> Result<(), Error> {
        self.screen.publish(state)
    }

    /// # Errors
    /// The screen's state queue is closed or full.
    pub fn mute(&self, muted: bool) -> Result<(), Error> {
        self.screen.presentation.muted(muted)
    }

    /// Run voice work with the runtime's lip sync and captions bound to it.
    pub async fn scope<F: Future>(&self, work: F) -> F::Output {
        let lips = self.screen.lips(Some(&self.config));
        let work = captions::scope(self.screen.captions(Some(&self.config), &self.trace), Box::pin(work));
        crate::bridge_world::scope(self.trace.world(), lips, work).await
    }

    /// # Errors
    /// The screen server failed to stop.
    pub async fn close(mut self) -> Result<(), Error> {
        self.screen.close().await
    }
}
