//! A webrtc-rs video peer for the fan-out: default codecs and interceptors
//! (NACK, RTCP reports), the configured interfaces and STUN servers, and the
//! events the fan-out needs (gathering complete, remote tracks, connected,
//! ended).
use super::keyframes;
use crate::{Error, PeerConfig, media_signal};
use rtc::{
    interceptor::{Registry, Slot},
    peer_connection::configuration::interceptor_registry::register_default_interceptors,
};
use std::{future::Future, pin::Pin, sync::Arc};
use tokio::{
    sync::{Notify, mpsc, watch},
    time::timeout,
};
use webrtc::{
    media_stream::track_remote::TrackRemote,
    peer_connection::{
        MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
        RTCIceGatheringState, RTCIceServer, RTCPeerConnectionState,
    },
};

type BoxFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub(super) struct Built {
    pub(super) connection: Arc<dyn PeerConnection>,
    gathered: Arc<Notify>,
    pub(super) tracks: mpsc::UnboundedReceiver<Arc<dyn TrackRemote>>,
    pub(super) connected: watch::Receiver<bool>,
    /// Set for good once the connection fails, disconnects or closes.
    pub(super) ended: watch::Receiver<bool>,
}

struct Handler {
    gathered: Arc<Notify>,
    tracks: mpsc::UnboundedSender<Arc<dyn TrackRemote>>,
    connected: watch::Sender<bool>,
    ended: watch::Sender<bool>,
}

impl PeerConnectionEventHandler for Handler {
    fn on_ice_gathering_state_change<'a, 'b>(&'a self, state: RTCIceGatheringState) -> BoxFuture<'b>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            if state == RTCIceGatheringState::Complete {
                self.gathered.notify_one();
            }
        })
    }

    fn on_connection_state_change<'a, 'b>(&'a self, state: RTCPeerConnectionState) -> BoxFuture<'b>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            self.connected.send_replace(state == RTCPeerConnectionState::Connected);
            if matches!(
                state,
                RTCPeerConnectionState::Failed | RTCPeerConnectionState::Disconnected | RTCPeerConnectionState::Closed
            ) {
                self.ended.send_replace(true);
            }
        })
    }

    fn on_track<'a, 'b>(&'a self, track: Arc<dyn TrackRemote>) -> BoxFuture<'b>
    where
        'a: 'b,
        Self: 'b,
    {
        Box::pin(async move {
            let _ = self.tracks.send(track);
        })
    }
}

pub(super) async fn build(config: &PeerConfig) -> Result<Built, Error> {
    media_signal::validate(config)?;
    let inventory = rtc::shared::ifaces::ifaces().map_err(|_| Error::Transport)?;
    let addresses = media_signal::addresses(config, inventory.into_iter().filter_map(|i| i.addr.map(|a| a.ip())));
    if addresses.is_empty() {
        return Err(Error::InvalidConfig);
    }
    let mut media = MediaEngine::default();
    media.register_default_codecs().map_err(|_| Error::InvalidConfig)?;
    let registry = register_default_interceptors(Registry::new(), &mut media)
        .map_err(|_| Error::InvalidConfig)?
        .with(Slot::Custom(keyframes::SLOT), keyframes::Keyframes::default());
    let servers = config
        .stun_servers
        .iter()
        .map(|url| RTCIceServer {
            urls: vec![url.clone()],
            ..Default::default()
        })
        .collect();
    let gathered = Arc::new(Notify::new());
    let (tracks, receiver) = mpsc::unbounded_channel();
    let (connected, watching) = watch::channel(false);
    let (ended, ending) = watch::channel(false);
    let handler = Handler {
        gathered: gathered.clone(),
        tracks,
        connected,
        ended,
    };
    let connection = Box::pin(
        PeerConnectionBuilder::new()
            .with_runtime(Arc::new(crate::media_runtime::MediaRuntime::default()))
            .with_configuration(RTCConfigurationBuilder::new().with_ice_servers(servers).build())
            .with_media_engine(media)
            .with_setting_engine(crate::media_peer::settings(config))
            .with_interceptor_registry(registry)
            .with_handler(Arc::new(handler))
            .with_udp_addrs(addresses)
            .build(),
    )
    .await
    .map_err(|_| Error::Transport)?;
    Ok(Built {
        connection: Arc::new(connection),
        gathered,
        tracks: receiver,
        connected: watching,
        ended: ending,
    })
}

/// Make the local offer or answer and wait for every candidate (no trickle).
pub(super) async fn local(built: &Built, answer: bool, config: &PeerConfig) -> Result<String, Error> {
    let connection = &built.connection;
    let description = if answer {
        connection.create_answer(None).await
    } else {
        connection.create_offer(None).await
    }
    .map_err(|_| Error::Transport)?;
    connection
        .set_local_description(description)
        .await
        .map_err(|_| Error::Transport)?;
    timeout(config.negotiation_timeout, built.gathered.notified())
        .await
        .map_err(|_| Error::Deadline)?;
    connection
        .local_description()
        .await
        .map(|description| description.sdp)
        .ok_or(Error::Transport)
}

/// Close a dropped peer in the background.
pub(super) fn close(connection: &Arc<dyn PeerConnection>) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let connection = connection.clone();
        runtime.spawn(async move {
            let _ = connection.close().await;
        });
    }
}
