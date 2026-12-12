//! Joint signaling/media owner; readiness requires ICE, DTLS and the data channel.
pub(super) mod voice_port;
use super::{
    Call, Event, Options,
    call_audio::{media_error, received, remote_audio},
    call_text::{renewal, setup_observer},
};
use crate::{Error, bridge_world::CallPort};
use echo_codex::{
    DynamicTool,
    codex_io::RpcIo,
    codex_protocol::{RequestId, ToolResult, TurnInterrupt},
};
use echo_core_api::{CallCommand, CallEvent, CallPhase, CallReceive, CallSetupStage, CallView};
use echo_media::{DropCounts, MediaPeer, PcmFrame, Peer, PeerState};
use std::collections::VecDeque;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::{Instant, timeout_at},
};

/// Media and signaling remain independently observable. `ReplyDone` does not drain PCM.
pub struct MediaEvent {
    control: Option<Event>,
    pub(super) audio: Option<PcmFrame>,
}

impl MediaEvent {
    #[must_use]
    pub fn control(event: Event) -> Self {
        Self {
            control: Some(event),
            audio: None,
        }
    }

    #[must_use]
    pub fn audio(frame: PcmFrame) -> Self {
        Self {
            control: None,
            audio: Some(frame),
        }
    }

    #[must_use]
    pub fn control_event(&self) -> Option<&Event> {
        self.control.as_ref()
    }

    pub(super) fn map_control(mut self, map: impl FnOnce(Event) -> Result<Self, Error>) -> Result<Self, Error> {
        match self.control.take() {
            Some(event) => map(event),
            None => Ok(self),
        }
    }

    #[must_use]
    pub fn into_parts(self) -> (Option<Event>, Option<PcmFrame>) {
        (self.control, self.audio)
    }
}

/// One call owns its media peer and exclusively borrows initialized app-server IO.
/// Always await close, then supervisor shutdown, on host failure/cancellation.
pub struct MediaCall<'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer = Peer> {
    pub(super) call: Call<'a, R, W>,
    pub(super) peer: P,
    early: VecDeque<Event>,
    pub(super) realtime: super::call_realtime::Realtime,
    state: CallPort,
    pub(super) trace: Option<crate::bridge_trace::Trace>,
    pub(super) trace_failed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// A silent Live voice's fresh peer, while it is made (`voice_retry`).
    pub(super) renewal: Option<echo_media::Renewal<P>>,
    /// Why the connect wait failed, for `call.start_failed`.
    cause: Option<&'static str>,
}

impl<'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'a, R, W, P> {
    pub(super) fn trace_timeout(&mut self, turn: &str) {
        if let Some(trace) = &mut self.call.tool_trace {
            trace.timeout(turn);
        }
    }
    pub fn trace_tools(
        &mut self,
        trace: crate::bridge_trace::Trace,
        catalog: &echo_delegation::codex_dispatch::Catalog,
        server: Option<&str>,
        screen: Option<crate::bridge_a2ui::Seen>,
    ) {
        self.trace = Some(trace.clone());
        let mut observer = crate::bridge_trace::ToolTrace::new(trace, catalog);
        observer.server(server);
        observer.connector_urls(screen);
        self.call.tool_trace = Some(observer);
    }
    /// # Errors
    /// The peer refused the setup observer.
    pub fn trace_setup(&mut self, trace: crate::bridge_trace::Trace) -> Result<(), Error> {
        self.peer
            .observe_setup(setup_observer(trace.clone(), self.trace_failed.clone()))
            .map_err(media_error)?;
        self.call.setup_trace = Some(trace.clone());
        self.trace = Some(trace);
        Ok(())
    }

    fn record_stage(&mut self, event: &'static str) -> Result<(), Error> {
        if self.trace_failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(Error::Trace);
        }
        if let Some(trace) = &mut self.call.setup_trace {
            trace.record(event, None, serde_json::json!({}))?;
        }
        Ok(())
    }

    pub fn new(io: &'a mut RpcIo<R, W>, peer: P) -> Self {
        Self {
            call: Call::new(io),
            peer,
            early: VecDeque::new(),
            realtime: super::call_realtime::Realtime::default(),
            state: CallPort::attach(),
            trace: None,
            trace_failed: std::sync::Arc::default(),
            renewal: None,
            cause: None,
        }
    }

    /// Offer, matching answer and connected media share one absolute deadline.
    /// # Errors
    /// No connected result on signaling-only success; failures close both owners.
    pub async fn start(
        &mut self,
        options: &Options<'_>,
        tools: Vec<DynamicTool>,
        deadline: Instant,
    ) -> Result<(), Error> {
        let (action, _) = self.state.send(|call| CallEvent::OpenRequested { call }).into_parts();
        if !matches!(action, Some(CallCommand::OpenPeer(_))) {
            return Err(Error::Input);
        }
        let result = if Instant::now() >= deadline {
            Err(Error::Deadline)
        } else {
            timeout_at(deadline, self.negotiate(options, tools, deadline))
                .await
                .unwrap_or(Err(Error::Deadline))
        };
        let diagnostic = match &result {
            Err(error) => self.diagnostic("call.start_failed", Some(error)),
            Ok(()) => Ok(()),
        };
        if result.is_err() {
            self.fail().await;
        } else {
            self.state.send(|call| CallEvent::PeerConnected { call });
            self.realtime = super::call_realtime::Realtime::new(self.events()).with_tools(&self.call.client);
        }
        if self.trace_failed.load(std::sync::atomic::Ordering::Acquire) {
            return Err(Error::Trace);
        }
        result.and(diagnostic)
    }

    async fn negotiate(
        &mut self,
        options: &Options<'_>,
        tools: Vec<DynamicTool>,
        deadline: Instant,
    ) -> Result<(), Error> {
        // Only thread preparation is independent of the offer. Keep the final
        // realtime request behind both results, with no spawned sibling task.
        let mut trace = self.call.setup_trace.clone();
        let ((offer, offered), ()) = tokio::try_join!(
            async {
                let offer = self.peer.offer().await.map_err(media_error)?;
                if let Some(trace) = &mut trace {
                    trace.record("call.offer_ready", None, serde_json::json!({}))?;
                }
                Ok((offer, Instant::now()))
            },
            self.call.prepare(options, tools, deadline),
        )?;
        self.setup_stage(CallSetupStage::SignalingStarted);
        if self.call.hold_live(options, &offer, offered)? {
            // The call port counts a held voice as set up, so the call serves
            // the agent turn's tools; its media follows (`agent_live`).
            self.setup_stage(CallSetupStage::AnswerReceived);
            self.setup_stage(CallSetupStage::AnswerApplied);
            return Ok(());
        }
        let answer = self.call.start_prepared(options, &offer, deadline).await?;
        self.setup_stage(CallSetupStage::AnswerReceived);
        self.peer.apply_answer(&answer).await.map_err(media_error)?;
        self.record_stage("call.answer_applied")?;
        self.setup_stage(CallSetupStage::AnswerApplied);
        let mut states = self.peer.states();
        loop {
            match *states.borrow_and_update() {
                PeerState::Connected => return self.record_stage("call.live_connected"),
                PeerState::Failed | PeerState::Closed => return self.connect_failed("peer_failed", Error::Unavailable),
                _ => (),
            }
            // Keep the process pipes flowing while ICE/DTLS completes. Preserve
            // early transcript/tool events, with the signaling queue's bound.
            tokio::select! {
                result = states.changed() => result.map_err(|_| Error::Unavailable)?,
                event = self.call.next() => match event {
                    Err(error) if self.call.realtime_error => return self.connect_failed("realtime_error", error),
                    Err(error) => return self.connect_failed("app_server", error),
                    Ok(Event::Closed) => return self.connect_failed("realtime_closed", Error::Unavailable),
                    Ok(Event::Other) => (),
                    Ok(_) if self.early.len() == 32 => return self.connect_failed("early_full", Error::Unavailable),
                    Ok(event) => self.early.push_back(event),
                },
            }
        }
    }

    fn connect_failed(&mut self, cause: &'static str, error: Error) -> Result<(), Error> {
        self.cause = Some(cause);
        Err(error)
    }

    /// A failed start adds its `cause`: the failed connect wait, else the error.
    fn diagnostic(&mut self, event: &'static str, error: Option<&Error>) -> Result<(), Error> {
        if let Some(trace) = &mut self.trace {
            let stage = self.state.view().unwrap_or_default().setup_stage.diagnostic();
            let mut fields =
                serde_json::json!({"stage":stage, "media_state":format!("{:?}", *self.peer.states().borrow())});
            if let Some(error) = error {
                fields["cause"] = serde_json::json!(self.cause.map_or_else(|| error.to_string(), str::to_owned));
            }
            trace.record(event, None, fields)?;
        }
        Ok(())
    }

    fn setup_stage(&self, stage: CallSetupStage) {
        self.state.send(|call| CallEvent::SetupStage { call, stage });
    }

    fn active(&self) -> Result<CallView, Error> {
        self.state
            .view()
            .filter(|view| view.phase == CallPhase::Connected)
            .ok_or(Error::Unavailable)
    }

    async fn fail(&mut self) {
        let (action, _) = self.state.send(|call| CallEvent::PeerFailed { call }).into_parts();
        if matches!(action, Some(CallCommand::ClosePeer(_))) {
            self.call.fail();
            let _ = self.peer.close().await;
            self.state.send(|call| CallEvent::PeerClosed { call });
        }
    }

    /// Forward a complete 20 ms mono/16 kHz frame. No bridge Opus encoding.
    /// # Errors
    /// Rejects nonactive sessions or the peer's fixed failure category.
    pub fn send(&self, frame: PcmFrame) -> Result<(), Error> {
        self.active()?;
        if self.media_held() {
            return Ok(());
        }
        self.peer.send(frame).map_err(media_error)?;
        self.realtime.uplinked(&frame);
        Ok(())
    }

    /// Like `send`, but a full bounded sender refuses the frame instead of
    /// evicting its oldest one. False leaves the frame with the caller.
    /// # Errors
    /// Rejects nonactive sessions or the peer's fixed failure category.
    pub fn try_send(&self, frame: PcmFrame) -> Result<bool, Error> {
        if self.active()?.phase == CallPhase::Connected && self.media_held() {
            return Ok(true);
        }
        let sent = self.peer.try_send(frame).map_err(media_error)?;
        if sent {
            self.realtime.uplinked(&frame);
        }
        Ok(sent)
    }

    /// Resolve once `try_send` can accept a frame, or the peer ended.
    pub fn send_ready(&self) -> impl Future<Output = ()> + Send + use<R, W, P> {
        self.peer.send_ready()
    }

    /// Cancellation-safe, fair polling of PCM and app-server events, also while idle.
    /// A realtime (v2) call also reads its own server events (`call_realtime`).
    /// # Errors
    /// Transport/media failure closes the generation; EOF is never reply completion.
    pub async fn next(&mut self) -> Result<MediaEvent, Error> {
        loop {
            let view = self.active()?;
            self.before_read(&view).await?;
            self.early.extend(self.realtime.release_due(Instant::now()));
            match self.early.pop_front() {
                // A close that came behind a held reply end still ends the call.
                Some(Event::Closed) => {
                    return self
                        .failed(Ok(MediaEvent::control(Event::Closed)), "call.control_failed")
                        .await;
                }
                Some(event) => return self.accept_media(MediaEvent::control(event)).await,
                None => {}
            }
            let due = self.wake_due();
            let (held, mut states) = (self.media_held(), self.peer.states());
            states.borrow_and_update();
            let (result, source) = tokio::select! {
                event = self.call.next() => (event.map(MediaEvent::control), "call.control_failed"),
                // A held voice's media connects later (`agent_live`).
                Ok(()) = states.changed(), if held => continue,
                frame = self.peer.recv(), if !held => (received(&self.state, view.receive_generation, &frame), "call.media_failed"),
                event = self.realtime.receive() => {
                    self.early.extend(self.realtime.server_event(event, Instant::now()));
                    continue;
                }
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => continue,
                renewed = renewal(&mut self.renewal) => { self.renewed(renewed)?; continue; }
            };
            self.heard(&result);
            let closed = matches!(
                result.as_ref().ok().and_then(MediaEvent::control_event),
                Some(Event::Closed)
            );
            if result.is_err() || (closed && self.realtime.due().is_none()) {
                return self.failed(result, source).await;
            }
            match result?.into_parts() {
                (Some(event), None) => self.early.extend(self.realtime.control(event, Instant::now())),
                (control, audio) => {
                    if let Some(frame) = &audio {
                        self.realtime.audio(frame, Instant::now());
                    }
                    return self.accept_media(MediaEvent { control, audio }).await;
                }
            }
        }
    }

    async fn failed(&mut self, result: Result<MediaEvent, Error>, source: &'static str) -> Result<MediaEvent, Error> {
        let diagnostic = self.diagnostic(source, None);
        if source == "call.media_failed"
            && let Some(trace) = &mut self.call.tool_trace
        {
            let _ = trace.close("failed", Some("media_failed"));
        }
        self.fail().await;
        result.and_then(|event| diagnostic.map(|()| event))
    }

    pub fn retire_audio(&mut self) {
        self.state.send(|call| CallEvent::RetireReceive { call });
    }

    /// Apply a held voice's answer (`agent_live`), renew its stale offer
    /// (`renew_offer`), retry a silent one
    /// (`voice_check`) or a silent wake (`wake_retry`), and finish a receive reset.
    async fn before_read(&mut self, view: &CallView) -> Result<(), Error> {
        self.agent_live().await?;
        self.renew_offer()?;
        self.voice_check()?;
        self.wake_retry()?;
        if view.receive == CallReceive::Resetting {
            self.finish_receive_reset(view.receive_generation).await?;
        }
        Ok(())
    }

    async fn finish_receive_reset(&mut self, generation: u64) -> Result<(), Error> {
        self.peer.reset_receive().await.map_err(media_error)?;
        self.state.send(|call| CallEvent::ReceiveReset { call, generation });
        self.record_stage("call.receive_reset")
    }

    async fn accept_media(&mut self, mut event: MediaEvent) -> Result<MediaEvent, Error> {
        if !matches!(event.control_event(), Some(Event::Transcript { role, done: false, .. }) if role == "assistant") {
            return Ok(event);
        }
        let (action, _) = self
            .state
            .send(|call| CallEvent::BumpReceiveGeneration { call })
            .into_parts();
        let Some(CallCommand::ResetReceive { generation, .. }) = action else {
            return Ok(event);
        };
        // Retain the boundary across cancelled next() polls. Replacement
        // control and PCM cannot escape until the receive task acknowledges.
        self.early.push_front(event.control.take().ok_or(Error::Input)?);
        self.finish_receive_reset(generation).await?;
        self.early
            .pop_front()
            .map(MediaEvent::control)
            .ok_or(Error::Unavailable)
    }

    /// # Errors
    /// Retains the signaling adapter's original-ID and one-answer restrictions.
    pub fn answer_tool(&mut self, id: &RequestId, result: &ToolResult) -> Result<(), Error> {
        self.active()?;
        self.call.answer_tool(id, result)
    }

    pub(super) async fn flush_tool_answer(&mut self) -> Result<(), Error> {
        self.call.flush_tool_answer().await
    }

    #[must_use]
    pub fn thread_id(&self) -> Option<&str> {
        self.call.thread_id()
    }

    /// # Errors
    /// Retains the signaling owner's lifecycle and correlation restrictions.
    pub fn interrupt(&mut self, params: &TurnInterrupt, deadline: Instant) -> Result<(), Error> {
        self.active()?;
        self.call.interrupt(params, deadline)
    }

    /// # Errors
    /// As `interrupt`; a missed acknowledgement never closes the call.
    pub fn interrupt_after_end(&mut self, params: &TurnInterrupt, deadline: Instant) -> Result<(), Error> {
        self.active()?;
        self.call.interrupt_after_end(params, deadline)
    }

    #[must_use]
    pub fn dropped_frames(&self) -> DropCounts {
        self.peer.dropped_frames()
    }
    /// The call's `oai-events` sender for camera frames; only a Realtime API (v2) call takes image items.
    pub(crate) fn events(&self) -> Option<std::sync::Arc<dyn echo_media::EventChannel>> {
        let realtime = self.protocol() == echo_config::LiveProtocol::Realtime;
        self.peer.events().filter(|_| realtime)
    }

    /// Take one already accepted PCM frame without waiting for future media.
    /// A pending receive is a local queue boundary, never remote audio EOF.
    /// # Errors
    /// Closed/failed media is not a successful drain. The host must close on error.
    pub async fn ready_audio(&mut self) -> Result<Option<PcmFrame>, Error> {
        let view = self.active()?;
        if view.receive == CallReceive::Resetting || self.media_held() {
            return Ok(None);
        }
        let frame = {
            let (state, mut receive) = (&self.state, std::pin::pin!(self.peer.recv()));
            std::future::poll_fn(|cx| match std::future::Future::poll(receive.as_mut(), cx) {
                std::task::Poll::Pending => std::task::Poll::Ready(Ok(None)),
                std::task::Poll::Ready(Ok(Some(frame))) => {
                    std::task::Poll::Ready(remote_audio(state, view.receive_generation, &frame).map(Some))
                }
                std::task::Poll::Ready(Ok(None)) => std::task::Poll::Ready(Err(Error::Unavailable)),
                std::task::Poll::Ready(Err(error)) => std::task::Poll::Ready(Err(media_error(error))),
            })
            .await
        };
        self.frame_heard(frame.as_ref().ok().and_then(Option::as_ref));
        frame
    }

    /// Await both stop acknowledgement/closed and peer worker/socket release.
    /// # Errors
    /// Cleanup of either side still runs when the other fails.
    pub async fn close(&mut self, deadline: Instant) -> Result<(), Error> {
        let Some(view) = self.state.view() else {
            return self.peer.close().await.map_err(media_error);
        };
        if view.phase == CallPhase::Closed {
            return Ok(());
        }
        let _ = self.call.rx_levels();
        self.early.clear();
        let (action, _) = self.state.send(|call| CallEvent::CloseRequested { call }).into_parts();
        let (control, media) =
            if view.phase == CallPhase::Connected && matches!(action, Some(CallCommand::ClosePeer(_))) {
                tokio::join!(self.call.stop(deadline), self.peer.close())
            } else {
                if view.phase != CallPhase::Fresh {
                    self.call.fail();
                }
                (Ok(()), self.peer.close().await)
            };
        self.state.send(|call| CallEvent::PeerClosed { call });
        control.and(media.map_err(media_error))
    }
}

#[cfg(test)]
#[path = "call_media_tests/call_media_tests.rs"]
mod tests;
