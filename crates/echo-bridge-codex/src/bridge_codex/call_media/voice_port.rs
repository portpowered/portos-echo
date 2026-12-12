//! The voice run's port onto a call: the media call and the tool session implement it (ADR 0056).
use super::MediaEvent;
use crate::{Error, bridge_wake::WakeReply};
use echo_media::PcmFrame;
use std::future::Future;
use tokio::time::Instant;

/// The same run owner accepts production media and memory-only component ports.
pub trait VoicePort {
    /// Bind the run identity, preserving queued tools' original binding.
    fn bind_session(&mut self, _run: Option<std::sync::Arc<()>>) {}
    /// Work waiting for the reply and speaker receipt to settle.
    fn wake_pending(&self) -> bool {
        false
    }
    fn wake_ready(&self) -> impl Future<Output = ()> + use<Self> {
        std::future::pending()
    }
    /// Deliver one wake at the settled reply boundary.
    fn deliver_wake(
        &mut self,
        _deadline: Instant,
        _cancelled: impl Future<Output = ()>,
    ) -> impl Future<Output = Result<WakeReply, Error>> {
        std::future::ready(Ok(WakeReply::None))
    }
    /// Bind Muse admission to the owning Wyoming run and its deadline.
    ///
    /// # Errors
    /// Returns an error if the current run cannot be read from its trace.
    fn start_muse_run(&mut self, _deadline: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn finish_muse_run(&mut self) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }
    /// Deliver an applied `end_session` answer; interrupt the running delegated turn.
    fn flush_session_answer(&mut self) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }
    fn end_remote(&mut self) -> impl Future<Output = Result<(), Error>> {
        self.flush_session_answer()
    }
    /// A connection's sign-in waits for the phone: an idle session stays open.
    fn connect_waiting(&self) -> bool {
        false
    }
    /// The call is ending: end a waiting sign-in without the call's IO.
    fn finish_connections(&mut self) -> impl Future<Output = ()> {
        std::future::ready(())
    }
    /// # Errors
    /// The bounded media sender must be available on an active call.
    fn send(&self, frame: PcmFrame) -> Result<(), Error>;
    /// Queue a frame; false retains it with the caller when the sender is full.
    /// # Errors
    /// See `send`.
    fn try_send(&self, frame: PcmFrame) -> Result<bool, Error> {
        self.send(frame).map(|()| true)
    }
    /// Resolve once `try_send` can accept a frame. Never borrows the port.
    fn uplink_ready(&self) -> impl Future<Output = ()> + use<Self> {
        std::future::ready(())
    }
    fn next(&mut self) -> impl Future<Output = Result<MediaEvent, Error>>;
    /// Never wait for future audio. EOF/error must be an error, not an empty queue.
    fn ready_audio(&mut self) -> impl Future<Output = Result<Option<PcmFrame>, Error>>;
    /// Mark the interrupted media generation for retirement at replacement.
    fn retire_audio(&mut self) {}
    /// Cumulative RTP packets missing from the call's receive sequence.
    fn rtp_lost(&self) -> u64 {
        0
    }
    /// The run's microphone chunks arrive in `format`, for the call's trace.
    fn capture_format(&self, format: echo_link::PcmFormat) {
        let _ = format;
    }
}
