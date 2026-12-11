//! The live view of a remote camera that an A2UI `CameraStream` shows: the
//! page's WebRTC signalling and its newest frame, served behind the pairing
//! token and answered by the bridge through [`CameraStreams`], so this crate
//! needs no bridge or Port OS dependency.
use serde::Serialize;
use std::{future::Future, pin::Pin};

pub use axum::body::Bytes;

pub(crate) mod http;
#[cfg(test)]
mod tests;

/// A boxed, sendable future borrowed from the streams and the call's arguments.
pub type StreamFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One STUN or TURN server the page's peer connection may use.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct IceServer {
    pub urls: Vec<String>,
}

/// What the page needs before it makes its offer; serialized as
/// `{"iceServers":[{"urls":[...]}]}`.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamConfig {
    pub ice_servers: Vec<IceServer>,
}

/// The camera's SDP answer and the session the page ends or posts frames to.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct StreamAnswer {
    pub session: String,
    pub sdp: String,
}

/// Why a camera stream call was refused; each maps to one HTTP status.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum StreamError {
    /// The component is not a `CameraStream` in a shown surface, or the session
    /// is unknown or ended (404).
    #[error("camera stream is not shown")]
    NotShown,
    /// Port OS refused the session (502 with this message).
    #[error("camera stream refused: {0}")]
    Refused(String),
    /// Port OS did not answer in time (504).
    #[error("camera stream timed out")]
    Timeout,
    /// The frame is over the limit (413).
    #[error("camera stream frame is too large")]
    TooLarge,
}

/// The bridge's side of the page's camera stream routes. Every call is made
/// only for a paired page; `open` is bounded by the route's 40 s timeout and
/// dropped when it fires.
pub trait CameraStreams: Send + Sync {
    /// The ICE servers for `component` of the shown `surface`.
    fn config<'a>(
        &'a self,
        surface: &'a str,
        component: &'a str,
    ) -> StreamFuture<'a, Result<StreamConfig, StreamError>>;

    /// Start the camera's session with the page's full SDP offer.
    fn open<'a>(
        &'a self,
        surface: &'a str,
        component: &'a str,
        sdp: String,
    ) -> StreamFuture<'a, Result<StreamAnswer, StreamError>>;

    /// End `session`; ending an unknown or ended session does nothing.
    fn end<'a>(&'a self, session: &'a str) -> StreamFuture<'a, ()>;

    /// Keep `jpeg` as the newest frame of `session`, in memory only.
    ///
    /// # Errors
    /// `NotShown` for an unknown or ended session, `TooLarge` over the limit.
    fn frame(&self, session: &str, jpeg: Bytes) -> Result<(), StreamError>;
}
