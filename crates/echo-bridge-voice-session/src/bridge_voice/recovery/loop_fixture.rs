//! What echo-bridge's owner tests reach in this layer: the capture source the loop-listen reservation
//! tests hold between replies, and the session tools' local host the prompt admission tests call.
use super::voice_tools::Tools;
use super::{
    Error, Notice, Options, VoicePort, session_controller::Controller, voice_listen::capture, voice_source::Source,
};
use crate::bridge_wake::LoopCapture;
use echo_agent_api::{ToolError, ToolHost, ToolResult};
use echo_link::{EchoLink, LinkEvents, MicFrame, MicrophoneRun};
use serde_json::Value;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::time::Instant;

/// One run's capture source.
pub struct LoopSource(Source);

impl LoopSource {
    /// A source on a session the enclosing World opens now, paced like the voice's unit tests.
    ///
    /// # Errors
    /// The World refused the session, or the reply audio could not be built.
    pub fn new(lead_ms: u16, muted: bool) -> Result<Self, Error> {
        let controller = Controller::open(Instant::now(), None)?;
        let standalone = crate::bridge_world::Controller::for_voice_fixture;
        Source::with_controller(lead_ms, muted, controller, standalone).map(Self)
    }

    /// The session's World token.
    #[must_use]
    pub fn token(&self) -> &Arc<()> {
        self.0.controller.token()
    }

    pub fn microphone_ended(&self) {
        self.0.controller.microphone_ended();
    }

    #[must_use]
    pub fn microphone_finished(&self) -> bool {
        self.0.controller.microphone_finished()
    }

    /// The loop whose tick the next reply answers.
    pub fn set_loop_reply(&mut self, owner: Option<LoopCapture>) {
        self.0.loop_reply = owner;
    }

    /// # Errors
    /// The uplink refused the frame.
    pub fn capture(&mut self, frame: Option<MicFrame>, port: &impl VoicePort) -> Result<bool, Error> {
        self.0.capture(frame, port)
    }

    pub fn retire_expired_loop_capture(&mut self, run: &mut Option<impl MicrophoneRun>) -> bool {
        self.0.retire_expired_loop_capture(run)
    }

    /// # Errors
    /// The uplink refused the frame, or `observe` failed.
    pub fn forward_frame(
        &mut self,
        run: &mut Option<impl MicrophoneRun>,
        frame: Option<MicFrame>,
        port: &impl VoicePort,
        observe: &mut impl FnMut(Notice) -> Result<(), Error>,
    ) -> Result<(), Error> {
        capture::forward_frame(&mut self.0, run, frame, port, observe)
    }

    #[must_use]
    pub fn loop_window(&self, options: &Options) -> Option<Duration> {
        capture::loop_window(&self.0, options)
    }

    /// # Errors
    /// The device or `observe` failed while the window held capture.
    pub async fn capture_after_reply<L: EchoLink>(
        &mut self,
        client: &L,
        input: (&mut L::Events, &mut Option<<L::Events as LinkEvents>::Run>),
        (port, options, loop_window): (&impl VoicePort, &Options, Option<Duration>),
        cancelled: impl Future<Output = ()>,
        observe: &mut impl FnMut(Notice) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let source = (&mut self.0, port, &mut None);
        capture::capture_after_reply(client, input, source, options, loop_window, cancelled, observe).await
    }
}

impl Tools {
    /// Calls the session's local host (notes, policy, Port OS) directly, past the session's routing.
    ///
    /// # Errors
    /// `Denied` when the session has no local host, or the host's own refusal.
    pub async fn call_local(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        let host = self.host.as_ref().ok_or(ToolError::Denied)?;
        host.call_tool(name, args, key).await
    }
}
