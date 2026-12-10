//! Caller-driven tool work shares the media owner's single process reader.
mod connections;
mod muse;
mod session_parts;
pub(crate) use muse::MuseTool;
pub(crate) use session_parts::SessionWiring;
pub use session_parts::{SessionCommand, SessionRequest, ToolBudget};

use super::{Event, MediaCall, MediaEvent, RetainedCall};
use crate::{Error, bridge_voice::VoicePort, bridge_world::DelegationPort};
use echo_agent_api::ToolHost;
use echo_codex::codex_protocol::{RequestId, ToolContent, ToolResult};
use echo_core_api::{DelegationCommand, DelegationEvent, ToolWork};
use echo_delegation::codex_dispatch::{Catalog, Dispatcher};
use echo_media::{MediaPeer, PcmFrame};
use std::{collections::VecDeque, future::Future, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, oneshot},
    time::Instant,
};

type Work<H> = Pin<Box<dyn Future<Output = (Dispatcher<H>, Option<ToolResult>)>>>;

/// One connected thread, one dispatcher and one bounded pending attempt.
/// The future is retained across cancelled `next` polls; no task is detached.
/// Turn completion cancels unfinished work before admitting the next turn.
/// Confirmation and MCP authorization remain exclusively at the supplied host.
/// The caller checks daily admission before opening the call and advertises
/// this catalog. Automatic model routing before notification cannot be undone.
/// World's delegation reducer owns the admitted turn and the pending request;
/// this service keeps the dispatcher, the wire request id and the work future.
pub struct ToolSession<'p, 'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H> {
    port: &'p mut MediaCall<'a, R, W, P>,
    dispatcher: Option<Dispatcher<H>>,
    work: Option<Work<H>>,
    request: Option<(u64, RequestId)>,
    cancel: Option<oneshot::Sender<()>>,
    thread: String,
    delegation: DelegationPort,
    deferred: VecDeque<Event>,
    budget: ToolBudget,
    session: Option<mpsc::Receiver<SessionRequest>>,
    skills_enabled: bool,
    run: Option<tokio::sync::watch::Sender<Option<Arc<()>>>>,
    current_run: Option<Arc<()>>,
    muse: Option<MuseTool>,
    screen: Option<crate::bridge_a2ui::CallInbox>,
    connections: Option<crate::bridge_connections::ConnectionDriver>,
}

impl<'p, 'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static>
    ToolSession<'p, 'a, R, W, P, H>
{
    /// Bind only after call negotiation; an old dispatcher is never reused.
    /// # Errors
    /// Missing thread or invalid dispatcher configuration.
    pub fn new(
        port: &'p mut MediaCall<'a, R, W, P>,
        host: H,
        catalog: Catalog,
        budget: ToolBudget,
    ) -> Result<Self, Error> {
        let thread = port.thread_id().ok_or(Error::Input)?.to_owned();
        let dispatcher = Dispatcher::new(host, catalog, thread.clone()).map_err(|_| Error::Input)?;
        let delegation = DelegationPort::bind(budget.world()).ok_or(Error::Unavailable)?;
        Ok(Self {
            port,
            dispatcher: Some(dispatcher),
            work: None,
            request: None,
            cancel: None,
            thread,
            delegation,
            deferred: VecDeque::new(),
            budget,
            session: None,
            skills_enabled: false,
            run: None,
            current_run: None,
            muse: None,
            screen: None,
            connections: None,
        })
    }

    pub(crate) fn trace_deadline(&mut self) {
        if let Some(turn) = self.delegation.turn() {
            self.port.trace_timeout(&turn);
        }
    }

    fn pending(&self) -> Option<echo_core_api::PendingTool> {
        self.delegation.view().pending
    }

    #[cfg(test)]
    pub(super) fn hold_work_for_fixture(&mut self) {
        let work = self.work.take().unwrap();
        self.work = Some(Box::pin(async move {
            std::future::pending::<()>().await;
            work.await
        }));
    }

    fn is_active(&self, thread: &str, turn: &str) -> bool {
        thread == self.thread && self.delegation.is_turn(turn)
    }

    /// Surface the composite host's session requests to the run controller.
    #[must_use]
    pub fn with_session(
        mut self,
        requests: mpsc::Receiver<SessionRequest>,
        run: tokio::sync::watch::Sender<Option<Arc<()>>>,
    ) -> Self {
        self.session = Some(requests);
        self.run = Some(run);
        self
    }

    /// Poll PCM, process IO and tool work fairly.
    /// Turn lifecycle remains observable after dispatch/cancellation accounting;
    /// an interrupted turn need not produce a realtime reply transcript.
    /// # Errors
    /// Bounded-queue overflow, invalid turn lifecycle, transport/media failure
    /// or refused output admission. The caller must await media/call cleanup.
    pub async fn next(&mut self) -> Result<MediaEvent, Error> {
        if self.pending().is_none()
            && let Some(event) = self.deferred.pop_front()
        {
            return self.observed_control(event);
        }
        tokio::select! {
            biased;
            result = completed(&mut self.work) => {
                self.settle(result)?;
                Ok(other())
            },
            // The pending dispatch awaits this answer; never block it on media.
            request = requested(&mut self.session) => {
                self.delegation.send(|call| DelegationEvent::SessionRequested { call });
                Ok(MediaEvent::control(Event::Session(request)))
            },
            // A screen action waits while the call still reads the last one's reply.
            action = session_parts::screen_action(&mut self.screen), if !self.port.text_pending() => {
                self.deliver(action);
                Ok(other())
            },
            outgoing = connections::step(&mut self.connections) => {
                self.forward(outgoing);
                Ok(other())
            },
            // Keep nested real-media polling off the main stack.
            event = Box::pin(self.port.next()) => event?.map_control(|event| match event {
                event @ (Event::Tool { .. } | Event::TurnStarted { .. } | Event::TurnCompleted { .. }) => {
                    self.observed_control(event)
                },
                Event::ReplyHandoff(id) => {
                    if let Some(muse) = &mut self.muse {
                        muse.handoff(id.clone());
                    }
                    Ok(MediaEvent::control(Event::ReplyHandoff(id)))
                },
                event @ (Event::ConnectLogin { .. } | Event::ConnectionReply(_)) => {
                    self.connection_event(event);
                    Ok(other())
                },
                event => Ok(MediaEvent::control(event)),
            }),
        }
    }

    fn observed_control(&mut self, event: Event) -> Result<MediaEvent, Error> {
        // Publish lifecycle only after the dispatcher has consumed it. Deferred
        // completion must still cancel pending effects before the caller sees it.
        let observed = match &event {
            Event::TurnStarted { thread, turn } if !self.is_active(thread, turn) => Event::TurnStarted {
                thread: thread.clone(),
                turn: turn.clone(),
            },
            Event::Tool { call, .. } if !self.delegation.view().turn_active => Event::TurnStarted {
                thread: call.thread_id.clone(),
                turn: call.turn_id.clone(),
            },
            Event::TurnCompleted { thread, turn, answered } if self.is_active(thread, turn) => Event::TurnCompleted {
                thread: thread.clone(),
                turn: turn.clone(),
                answered: *answered,
            },
            _ => Event::Other,
        };
        let deferred = self.pending().is_some();
        self.control(event)?;
        let rejected_start = match &observed {
            Event::TurnStarted { thread, turn } => !self.is_active(thread, turn),
            _ => false,
        };
        Ok(if deferred || rejected_start {
            other()
        } else {
            MediaEvent::control(observed)
        })
    }

    fn control(&mut self, event: Event) -> Result<(), Error> {
        if self.pending().is_some() {
            if self.deferred.len() == 32 {
                return Err(Error::Unavailable);
            }
            if let Event::TurnCompleted { thread, turn, .. } = &event
                && self.is_active(thread, turn)
            {
                let command = self
                    .delegation
                    .send(|call| DelegationEvent::TurnCompleting { call, turn });
                self.cancel_work(command);
                // Retire this turn before any queued request can execute.
                self.deferred.push_front(event);
            } else {
                self.deferred.push_back(event);
            }
            return Ok(());
        }
        match event {
            Event::TurnStarted { thread, turn } => {
                self.start_turn(&thread, &turn)?;
            }
            Event::TurnCompleted { thread, turn, .. } => {
                let dispatcher = self.dispatcher.as_mut().ok_or(Error::Unavailable)?;
                if dispatcher.finish_turn(&thread, &turn).is_ok() {
                    self.delegation
                        .send(|call| DelegationEvent::TurnFinished { call, turn: &turn });
                    if let Some(muse) = &mut self.muse {
                        muse.finish_turn();
                    }
                }
            }
            Event::Tool { id, mut call } => {
                if !self.delegation.view().turn_active
                    && self
                        .dispatcher
                        .as_mut()
                        .ok_or(Error::Unavailable)?
                        .start_turn(&call.thread_id, &call.turn_id)
                        .is_ok()
                {
                    self.admit_turn(&call.turn_id)?;
                }
                crate::bridge_voice::normalize_skill_arguments(&mut call, self.skills_enabled);
                self.dispatch(id, call)?;
            }
            _ => return Err(Error::Input),
        }
        Ok(())
    }

    fn dispatch(&mut self, id: RequestId, call: echo_codex::codex_protocol::ToolCall) -> Result<(), Error> {
        let mut dispatcher = self.dispatcher.take().ok_or(Error::Unavailable)?;
        let local = call.tool == crate::bridge_muse::TOOL;
        let work = if local { ToolWork::Muse } else { ToolWork::Dispatch };
        let Some(DelegationCommand::Dispatch { request, .. }) = self
            .delegation
            .send(|call| DelegationEvent::ToolRequested { call, work })
        else {
            self.dispatcher = Some(dispatcher);
            return Err(Error::Unavailable);
        };
        let (cancel, cancelled) = oneshot::channel();
        self.request = Some((request, id));
        self.cancel = Some(cancel);
        let invocation = self
            .muse
            .as_ref()
            .filter(|_| local)
            .and_then(|muse| muse.invocation(&call.turn_id));
        self.work = Some(Box::pin(async move {
            let outcome = if local {
                Some(
                    dispatcher
                        .dispatch_local(&call, crate::bridge_muse::TOOL, async move |args| {
                            muse::invoke(invocation, args, cancelled).await
                        })
                        .await,
                )
            } else {
                tokio::select! {
                    biased;
                    _ = cancelled => None,
                    outcome = Box::pin(dispatcher.dispatch(&call)) => Some(outcome),
                }
            };
            (dispatcher, outcome)
        }));
        Ok(())
    }

    fn start_turn(&mut self, thread: &str, turn: &str) -> Result<(), Error> {
        // A first tool request may precede the matching lifecycle notification.
        if self.is_active(thread, turn) {
            return Ok(());
        }
        let dispatcher = self.dispatcher.as_mut().ok_or(Error::Unavailable)?;
        dispatcher.start_turn(thread, turn).map_err(|_| Error::Unavailable)?;
        self.admit_turn(turn)
    }

    fn admit_turn(&mut self, turn: &str) -> Result<(), Error> {
        self.delegation.send(|call| DelegationEvent::TurnStarted { call, turn });
        if let Some(muse) = &mut self.muse {
            muse.start_turn(turn);
        }
        // Keep the turn's owner even when the next wake wins the device poll.
        if let Some(owner) = &self.run {
            owner.send_replace(self.current_run.clone());
        }
        if self.budget.admit_turn().is_err()
            && let Some(DelegationCommand::Interrupt { due, .. }) =
                self.delegation.send(|call| DelegationEvent::BudgetRefused { call })
            && let Some(params) = self.dispatcher.as_mut().and_then(Dispatcher::refuse_budget)
        {
            self.port.interrupt(&params, self.delegation.deadline(due))?;
        }
        Ok(())
    }

    /// Signal the pending work only when World admits its cancellation.
    fn cancel_work(&mut self, command: Option<DelegationCommand>) {
        if matches!(command, Some(DelegationCommand::Cancel { .. }))
            && let Some(cancel) = self.cancel.take()
        {
            let _ = cancel.send(());
        }
    }

    fn cancel_pending(&mut self) {
        let command = self.delegation.send(|call| DelegationEvent::CancelRequested { call });
        self.cancel_work(command);
    }

    fn settle(&mut self, (dispatcher, result): (Dispatcher<H>, Option<ToolResult>)) -> Result<(), Error> {
        self.work = None;
        self.cancel = None;
        self.dispatcher = Some(dispatcher);
        let (request, id) = self.request.take().ok_or(Error::Unavailable)?;
        let answer = self.delegation.send(|call| DelegationEvent::Settled { call, request });
        if !matches!(answer, Some(DelegationCommand::Answer { .. })) {
            return Err(Error::Unavailable);
        }
        let result = result.unwrap_or_else(|| ToolResult {
            content_items: vec![ToolContent::InputText {
                text: "tool request cancelled".into(),
            }],
            success: false,
        });
        self.port.answer_tool(&id, &result)
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static> RetainedCall
    for ToolSession<'_, '_, R, W, P, H>
{
    async fn refresh_wake_time(&mut self, deadline: Instant, cancelled: impl Future<Output = ()>) -> Result<(), Error> {
        // The voice's instructions are from call start; the screen may have changed since.
        let screen = match &self.screen {
            Some(inbox) => inbox.screen_now().await,
            None => None,
        };
        self.port
            .refresh_wake_context(screen.as_deref(), deadline, cancelled)
            .await
    }
    async fn run_open(&mut self, open: bool) -> Result<(), Error> {
        RetainedCall::run_open(&mut *self.port, open).await
    }
}

impl<'p, 'a, R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static> VoicePort
    for ToolSession<'p, 'a, R, W, P, H>
{
    fn send(&self, frame: PcmFrame) -> Result<(), Error> {
        self.port.send(frame)
    }
    fn try_send(&self, frame: PcmFrame) -> Result<bool, Error> {
        self.port.try_send(frame)
    }
    fn uplink_ready(&self) -> impl Future<Output = ()> + use<'p, 'a, R, W, P, H> {
        self.port.send_ready()
    }
    async fn next(&mut self) -> Result<MediaEvent, Error> {
        Box::pin(Self::next(self)).await
    }
    async fn ready_audio(&mut self) -> Result<Option<PcmFrame>, Error> {
        self.port.ready_audio().await
    }
    fn retire_audio(&mut self) {
        self.port.retire_audio();
    }
    fn connect_waiting(&self) -> bool {
        self.connections
            .as_ref()
            .is_some_and(crate::bridge_connections::ConnectionDriver::waiting)
    }
    async fn finish_connections(&mut self) {
        if let Some(connections) = &mut self.connections {
            connections.finish().await;
        }
    }
    fn rtp_lost(&self) -> u64 {
        self.port.dropped_frames().lost
    }
    fn capture_format(&self, format: echo_link::PcmFormat) {
        VoicePort::capture_format(&*self.port, format);
    }
    fn bind_session(&mut self, run: Option<Arc<()>>) {
        if let Some(screen) = &mut self.screen {
            screen.bind(run.is_some());
        }
        self.current_run = run;
    }
    fn start_muse_run(&mut self, deadline: Instant) -> Result<(), Error> {
        if let Some(muse) = &mut self.muse {
            muse.start_run(deadline)?;
        }
        Ok(())
    }
    async fn finish_muse_run(&mut self) -> Result<(), Error> {
        if let Some(muse) = &mut self.muse {
            muse.finish_run();
        }
        if self.pending().is_some_and(|pending| pending.work == ToolWork::Muse) {
            self.cancel_pending();
            let (dispatcher, _) = completed(&mut self.work).await;
            self.settle((dispatcher, None))?;
        }
        Ok(())
    }
    async fn flush_session_answer(&mut self) -> Result<(), Error> {
        if self.pending().is_some_and(|pending| pending.session_answer) {
            let result = completed(&mut self.work).await;
            self.settle(result)?;
        }
        self.port.flush_tool_answer().await?;
        // Interrupt a delegated turn after its end_session answer.
        let completing = self
            .deferred
            .iter()
            .any(|event| matches!(event, Event::TurnCompleted { .. }));
        match self.delegation.turn().filter(|_| !completing) {
            Some(turn_id) => {
                let params = echo_codex::codex_protocol::TurnInterrupt {
                    thread_id: self.thread.clone(),
                    turn_id,
                };
                match self
                    .port
                    .interrupt_after_end(&params, Instant::now() + Duration::from_secs(2))
                {
                    Err(Error::Input | Error::Unavailable) => Ok(()),
                    result => result,
                }
            }
            None => Ok(()),
        }
    }

    async fn end_remote(&mut self) -> Result<(), Error> {
        if self.pending().is_some_and(|pending| !pending.cancelled) {
            self.cancel_pending();
            let (dispatcher, _) = completed(&mut self.work).await;
            self.settle((dispatcher, None))?;
        }
        self.flush_session_answer().await?;
        self.port.flush_tool_answer().await
    }
}

async fn completed<H>(work: &mut Option<Work<H>>) -> (Dispatcher<H>, Option<ToolResult>) {
    match work {
        Some(work) => work.await,
        None => std::future::pending().await,
    }
}

async fn requested(session: &mut Option<mpsc::Receiver<SessionRequest>>) -> SessionRequest {
    match session {
        Some(requests) => match requests.recv().await {
            Some(request) => request,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

fn other() -> MediaEvent {
    MediaEvent::control(Event::Other)
}
