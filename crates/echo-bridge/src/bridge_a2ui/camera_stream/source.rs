//! Where a camera's video comes from and how a page gets it: the bridge is the
//! camera's WebRTC peer (echo-media's [`Upstream`]), signalled through Port OS,
//! and each page is a local peer of the bridge's fan-out ([`Fanout::subscribe`]).
//! A fake [`Source`] stands in for both in tests.
use super::portos::{self, Portos};
use echo_agent_api::ToolError;
use echo_media::{Fanout, Feed, PeerConfig, Upstream};
use echo_screen_server::{StreamError, StreamFuture};
use std::{any::Any, sync::Arc};
use tokio::{sync::watch, time::Duration};

/// Port OS's `endpoint_query` answer, bounded.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
const END_TIMEOUT: Duration = Duration::from_secs(10);
/// ICE gathering toward the camera, with the route's STUN servers.
const GATHER_TIMEOUT: Duration = Duration::from_secs(5);
/// A page's peer: gathering, and the camera's first packet (its codec).
const LOCAL_TIMEOUT: Duration = Duration::from_secs(10);
/// echo-media takes at most this many STUN servers.
const STUN_MAX: usize = 8;

/// What keeps a session or a subscriber alive; dropping it closes its peer.
pub(crate) type Held = Box<dyn Any + Send + Sync>;

/// One upstream session at the camera.
pub(crate) struct Session {
    pub(crate) id: String,
    /// How long the camera keeps it.
    pub(crate) lasts: Duration,
    /// True once the camera's connection failed, disconnected or closed.
    pub(crate) ended: watch::Receiver<bool>,
    pub(crate) held: Held,
}

/// Opens the camera's upstream sessions and the pages' subscribers.
pub(crate) trait Source: Send + Sync {
    /// Start a session at `endpoint` whose video feeds `feed`.
    fn start<'a>(&'a self, endpoint: &'a str, feed: Feed) -> StreamFuture<'a, Result<Session, StreamError>>;

    /// End `session` at `endpoint`, briefly.
    fn stop<'a>(&'a self, endpoint: &'a str, session: Session) -> StreamFuture<'a, ()>;

    /// Answer a page's `offer` with a local subscriber of `fanout`.
    fn subscribe<'a>(
        &'a self,
        fanout: &'a Fanout,
        offer: &'a str,
    ) -> StreamFuture<'a, Result<(Held, String), StreamError>>;
}

/// The real source: Port OS signalling and webrtc-rs peers.
pub(crate) struct PortosSource {
    portos: Arc<dyn Portos>,
}

impl PortosSource {
    pub(crate) fn new(portos: Arc<dyn Portos>) -> Self {
        Self { portos }
    }

    async fn started(&self, endpoint: &str, feed: Feed) -> Result<Session, StreamError> {
        let call = self.portos.call(portos::QUERY, portos::query(endpoint));
        let result = match tokio::time::timeout(QUERY_TIMEOUT, call).await {
            Err(_) => return Err(StreamError::Timeout),
            Ok(Err(error)) => return Err(StreamError::Refused(unreachable(&error))),
            Ok(Ok(result)) => result,
        };
        let mut route = portos::route(&result).ok_or_else(|| refused("The camera has no live view."))?;
        route.stun.truncate(STUN_MAX);
        let config = PeerConfig {
            stun_servers: route.stun,
            negotiation_timeout: GATHER_TIMEOUT,
            ..PeerConfig::default()
        };
        let (upstream, offer) = Upstream::offer(&config, &route.lines)
            .await
            .map_err(|_| refused("The live view could not start."))?;
        let (Some(session), Some(key)) = (portos::uuid(), portos::uuid()) else {
            return Err(refused("No session id is available."));
        };
        let mut pending = Pending::armed(self.portos.clone(), endpoint, &session);
        let result = self
            .portos
            .call(portos::CONTROL, portos::initiate(endpoint, &session, &offer, &key))
            .await
            .map_err(|error| StreamError::Refused(unreachable(&error)))?;
        let answer = portos::answer(&result).map_err(|reason| {
            pending.defuse();
            StreamError::Refused(reason)
        })?;
        upstream
            .attach(&answer, feed)
            .await
            .map_err(|_| refused("The camera's answer could not be used."))?;
        pending.defuse();
        Ok(Session {
            id: session,
            lasts: Duration::from_secs(portos::SESSION_SECONDS),
            ended: upstream.ended(),
            held: Box::new(upstream),
        })
    }
}

impl Source for PortosSource {
    fn start<'a>(&'a self, endpoint: &'a str, feed: Feed) -> StreamFuture<'a, Result<Session, StreamError>> {
        Box::pin(self.started(endpoint, feed))
    }

    fn stop<'a>(&'a self, endpoint: &'a str, session: Session) -> StreamFuture<'a, ()> {
        Box::pin(async move {
            drop(session.held);
            disconnect(self.portos.clone(), endpoint.to_owned(), session.id).await;
        })
    }

    fn subscribe<'a>(
        &'a self,
        fanout: &'a Fanout,
        offer: &'a str,
    ) -> StreamFuture<'a, Result<(Held, String), StreamError>> {
        Box::pin(async move {
            // The page is on this device; with no ICE servers it offers host candidates.
            let config = PeerConfig {
                allow_loopback: true,
                negotiation_timeout: LOCAL_TIMEOUT,
                ..PeerConfig::default()
            };
            let (subscriber, answer) = fanout
                .subscribe(offer, &config)
                .await
                .map_err(|_| refused("The live view could not reach the screen."))?;
            Ok((Box::new(subscriber) as Held, answer))
        })
    }
}

fn refused(words: &str) -> StreamError {
    StreamError::Refused(words.into())
}

pub(super) fn unreachable(error: &ToolError) -> String {
    match error {
        ToolError::Denied => "Port OS access to this camera is not permitted.".into(),
        _ => "Port OS could not be reached.".into(),
    }
}

async fn disconnect(portos: Arc<dyn Portos>, endpoint: String, session: String) {
    let Some(key) = portos::uuid() else { return };
    let call = portos.call(portos::CONTROL, portos::disconnect(&endpoint, &session, &key));
    let _ = tokio::time::timeout(END_TIMEOUT, call).await;
}

/// An offer whose answer is not yet in use: dropped armed (failed, or the
/// open was dropped), it disconnects the session Port OS may have started.
struct Pending {
    armed: Option<(Arc<dyn Portos>, String, String)>,
}

impl Pending {
    fn armed(portos: Arc<dyn Portos>, endpoint: &str, session: &str) -> Self {
        Self {
            armed: Some((portos, endpoint.to_owned(), session.to_owned())),
        }
    }

    fn defuse(&mut self) {
        self.armed = None;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let (Some((portos, endpoint, session)), Ok(runtime)) =
            (self.armed.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(disconnect(portos, endpoint, session));
        }
    }
}
