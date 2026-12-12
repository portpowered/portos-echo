//! What echo-bridge's endpoint tests reach in the voice owner: the voice's admission serving a fake
//! device with an in-memory media peer, and the serving options and peer the owner's own tests share.
use super::{
    Notice, ServeNotice, ServeOptions, SessionNotice, SessionOptions, remote_admission, retained_link::Retained,
    voice_admission::service, voice_tools::Tools, voice_view::View,
};
use crate::{Error, bridge_codex, bridge_health::Health, bridge_screen::Screen, bridge_trace::Trace};
use echo_codex::codex_io::RpcIo;
use echo_link::{EchoLink, LinkConnector, LinkEvent};
use echo_media::MediaPeer;
use std::{future::Future, path::Path, sync::Arc, time::Duration};
use tokio::{io::DuplexStream, sync::Notify};

/// A media peer that connects at once, sends nowhere and never receives.
pub struct MemoryPeer;
impl MediaPeer for MemoryPeer {
    fn create(_: echo_media::PeerConfig) -> impl Future<Output = Result<Self, echo_media::Error>> {
        std::future::ready(Ok(Self))
    }
    fn offer(&self) -> impl Future<Output = Result<String, echo_media::Error>> {
        std::future::ready(Ok("fixture-offer".into()))
    }
    fn apply_answer(&self, _: &str) -> impl Future<Output = Result<(), echo_media::Error>> {
        std::future::ready(Ok(()))
    }
    fn states(&self) -> tokio::sync::watch::Receiver<echo_media::PeerState> {
        tokio::sync::watch::channel(echo_media::PeerState::Connected).1
    }
    fn observe_setup(&self, observer: echo_media::SetupObserver) -> Result<(), echo_media::Error> {
        observer(echo_media::SetupStage::IceConnected)?;
        observer(echo_media::SetupStage::DataChannelOpen)
    }
    fn send(&self, _: echo_media::PcmFrame) -> Result<(), echo_media::Error> {
        Ok(())
    }
    async fn recv(&mut self) -> Result<Option<echo_media::PcmFrame>, echo_media::Error> {
        std::future::pending().await
    }
    fn dropped_frames(&self) -> echo_media::DropCounts {
        echo_media::DropCounts::default()
    }
    fn close(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        std::future::ready(Ok(()))
    }
}

/// Serving options with short windows and the voice fixture's pacing floor.
#[must_use]
pub fn admission_options() -> ServeOptions<'static> {
    ServeOptions {
        kill_path: None,
        call: bridge_codex::Options {
            model: Some("fixture-model"),
            effort: Some("low"),
            speed: echo_config::DelegateSpeed::Standard,
            time_zone: Some("Europe/Berlin"),
            wake_time: crate::bridge_time::now,
            web_search: echo_config::WebSearch::default(),
            exec_cwd: None,
            connections: None,
            instructions: "configured\n\u{8a9e} \n",
            prompt: "live\n\u{8a9e} \n",
        },
        tools: vec![],
        session: SessionOptions {
            listen_timeout: None,
            session_max: Duration::from_secs(600),
            idle: Duration::from_secs(1),
            response_timeout: Duration::from_secs(1),
            played_timeout: Duration::from_secs(1),
            standalone_world: crate::bridge_world::Controller::for_voice_fixture,
            reply_lead_ms: 200,
            muted: false,
        },
        connect_timeout: Duration::from_secs(2),
    }
}

/// Serves the example configuration's voice, without MCP servers, over `stream` until `cancelled`,
/// signalling `ready` once it serves and `stale` on a stale remote capture or a mute.
///
/// # Errors
/// The example configuration, the screen, the trace, the tools or the device could not open, or
/// the admission's own failure.
pub async fn endpoint(
    connector: impl LinkConnector,
    stream: DuplexStream,
    cancelled: impl Future<Output = ()>,
    (ready, stale): (&Notify, &Notify),
    (home, remote_mic): (&Path, bool),
) -> Result<(), Error> {
    let example = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/bridge.example.toml"
    ));
    let mut config = echo_config::BridgeConfig::from_toml_str(example).map_err(|_| Error::Input)?;
    config.mcp.server.clear();
    config.audit.log_dir = home.join("audit");
    let screen = Screen::bind(None).await?;
    let mut trace = Trace::open(&home.join("voice-trace"), "api_key")?;
    let health = Health::offline();
    let mut presentation_trace = trace.clone();
    let mut view = View::new(&screen, &health, &mut presentation_trace);
    let mut tools = Tools::new(&config, Arc::new(|| 0));
    tools.open(&config, &screen, &mut trace, None).await?;
    let (read, write) = tokio::io::split(stream);
    let mut io = RpcIo::new(read, write, echo_codex::codex_rpc::Limits::default()).map_err(|_| Error::Control)?;
    let retained = Retained::new(connector);
    let mut link = retained.connect().await?;
    link.enable_capture(30).await?;
    let kill = home.join("voice-disabled");
    let mut configured = admission_options();
    configured.kill_path = Some(&kill);
    configured.session.listen_timeout = Some(Duration::from_secs(8));
    let observe = |notice: ServeNotice| {
        let signal = match &notice {
            ServeNotice::Ready => Some(ready),
            ServeNotice::Device(LinkEvent::StaleRemoteCapture | LinkEvent::Mute(_))
            | ServeNotice::Session(SessionNotice::Run(Notice::Device(LinkEvent::Mute(_)))) => Some(stale),
            _ => None,
        };
        view.observe(notice)?;
        if let Some(signal) = signal {
            signal.notify_one();
        }
        Ok(())
    };
    let remote = Some(remote_admission::Options::retained(remote_mic));
    let context = (Some(&mut tools), Some(trace), false, None, remote);
    let result = service(
        &mut link,
        &mut io,
        configured,
        async || Ok(MemoryPeer),
        cancelled,
        observe,
        context,
    )
    .await;
    tools.close().await;
    retained.close().await;
    health.close().await;
    result
}
