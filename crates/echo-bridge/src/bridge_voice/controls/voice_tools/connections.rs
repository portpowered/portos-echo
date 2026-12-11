//! One call's session tools, with the connection tools' owner (MCP
//! connections Task 7). The owner is made per call: it answers through that
//! call's tool session, which owns the app server's IO.
use super::{Local, Mcp, Policy, Session, Tools};
use crate::{
    Error,
    bridge_codex::SessionWiring,
    bridge_connections::{ConnectionWiring, Connections, ConnectionsOptions},
    bridge_mcp::bridge_presentation::Presentation,
    bridge_runtime::bridge_screen::Screen,
    bridge_trace::Trace,
};
use echo_config::BridgeConfig;
use std::sync::Arc;
use tokio::sync::mpsc;

/// The runner tool host of one call.
type CallSession = Session<Local<Policy<Mcp>>>;

/// What each call's connections owner is made from.
pub(super) struct Offer {
    config: BridgeConfig,
    presentation: Presentation,
    trace: Trace,
}

impl Offer {
    /// The saved list lives in the home overlay, so only a home offers the tools.
    pub(super) fn open(config: &BridgeConfig, screen: &Screen, trace: &Trace) -> Option<Box<Self>> {
        config.home.as_ref()?;
        Some(Box::new(Self {
            config: config.clone(),
            presentation: screen.presentation.clone(),
            trace: trace.clone(),
        }))
    }

    /// The owner for one call; `portos` is the call's Port OS grant owner.
    fn wiring(
        &self,
        portos: Option<Arc<crate::bridge_mcp::Grant>>,
    ) -> (
        mpsc::Sender<crate::bridge_connections::ConnectionRequest>,
        ConnectionWiring,
    ) {
        // The callback front's TLS pair sits beside the config, where last-good copies it.
        let private = crate::bridge_state::private_dir()
            .or_else(|| self.config.home.as_ref().map(|home| home.dir.clone()))
            .unwrap_or_default();
        let owner = Connections::new(
            self.config.clone(),
            ConnectionsOptions::production(&self.config.connections),
            private,
            Arc::new(crate::bridge_state::connection),
        )
        .with_screen(Some(self.presentation.clone()), Some(self.trace.clone()))
        .with_portos(portos);
        let (sender, requests) = mpsc::channel(1);
        let wiring = ConnectionWiring {
            owner,
            requests,
            cancels: Some(self.presentation.connect_cancels()),
        };
        (sender, wiring)
    }
}

impl Tools {
    /// One call's session tools and the run owner's side of them. One
    /// bounded request at a time; the dispatch awaits the run's answer.
    pub(in crate::bridge_voice) fn session_parts(&self) -> Result<(CallSession, SessionWiring), Error> {
        let (requests, receiver) = mpsc::channel(1);
        let (run_token, active) = tokio::sync::watch::channel(None);
        let host = self.host.as_ref().ok_or(Error::Unavailable)?.clone();
        let screen = (self.a2ui.clone(), self.faces());
        let session = Session::new(host, self.skills.clone(), requests, active, screen)
            .with_audio(super::audio::Audio::new(self.home.clone(), self.trace.clone()))
            .with_timers(self.timers.clone())
            .with_upload(
                self.home
                    .clone()
                    .map(|home| super::upload::Upload::new(home, self.trace.clone())),
            )
            .with_cloud(self.cloud.as_ref().map(crate::bridge_cloud::Cloud::for_call));
        let (session, connections) = match &self.connections {
            Some(offer) => {
                let (sender, wiring) = offer.wiring(self.grant());
                (session.with_connections(sender), Some(wiring))
            }
            None => (session, None),
        };
        let wiring = SessionWiring {
            requests: receiver,
            run: run_token,
            skills_enabled: self.skills.is_enabled(),
            muse: self.muse_for_call(),
            screen: self.a2ui.clone(),
            connections,
        };
        Ok((session, wiring))
    }
}
