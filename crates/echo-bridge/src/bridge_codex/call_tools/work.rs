//! Caller-owned work and the correlation between reducer ordinals and wire IDs.
use super::{ToolSession, muse};
use crate::Error;
use echo_agent_api::ToolHost;
use echo_codex::codex_protocol::{RequestId, ToolCall, ToolContent, ToolResult};
use echo_core_api::{DelegationCommand, DelegationEvent, ToolWork};
use echo_media::MediaPeer;
use std::{future::Future, pin::Pin};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::oneshot,
    time::Instant,
};

pub(super) struct Work {
    pub(super) kind: ToolWork,
    result: Pin<Box<dyn Future<Output = Option<ToolResult>>>>,
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer, H: ToolHost + 'static> ToolSession<'_, '_, R, W, P, H> {
    pub(super) fn dispatch(&mut self, id: RequestId, call: ToolCall) -> Result<(), Error> {
        let local = call.tool == crate::bridge_muse::TOOL;
        let kind = if local { ToolWork::Muse } else { ToolWork::Dispatch };
        let Some(DelegationCommand::Dispatch { request, .. }) = self
            .delegation
            .send(|call| DelegationEvent::ToolRequested { call, work: kind })
        else {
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
        let dispatcher = self.dispatcher.clone();
        let result = Box::pin(async move {
            let mut dispatcher = dispatcher.lock().await;
            if local {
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
            }
        });
        self.work = Some(Work { kind, result });
        Ok(())
    }

    /// Signal the pending work only when World admits its cancellation.
    pub(super) fn cancel_work(&mut self, command: Option<DelegationCommand>) {
        if matches!(command, Some(DelegationCommand::Cancel { .. }))
            && let Some(cancel) = self.cancel.take()
        {
            let _ = cancel.send(());
        }
    }

    pub(super) fn cancel_pending(&mut self) {
        let command = self.delegation.send(|call| DelegationEvent::CancelRequested { call });
        self.cancel_work(command);
    }

    pub(super) fn expire_cancellation(&mut self) -> Result<(), Error> {
        let Some(DelegationCommand::Answer { request, .. }) = self.delegation.tick_cancellation() else {
            return Ok(());
        };
        let Some((ordinal, _)) = &self.request else {
            return Err(Error::Unavailable);
        };
        if *ordinal != request {
            return Err(Error::Unavailable);
        }
        let (_, id) = self.request.take().ok_or(Error::Unavailable)?;
        self.cancel = None;
        // Dropping dispatch releases the same dispatcher with its admission history.
        // Muse must still join its remote cancellation before admitting new work.
        if self.work.as_ref().is_some_and(|work| work.kind == ToolWork::Dispatch) {
            self.work = None;
        }
        self.port.answer_tool(&id, &cancelled_result())
    }

    pub(super) fn settle(&mut self, result: Option<ToolResult>) -> Result<(), Error> {
        self.work = None;
        self.cancel = None;
        self.expire_cancellation()?;
        // Muse can finish cleanup after its wire request was already answered.
        let Some((request, id)) = self.request.take() else {
            return Ok(());
        };
        let answer = self.delegation.send(|call| DelegationEvent::Settled { call, request });
        if !matches!(answer, Some(DelegationCommand::Answer { .. })) {
            return Err(Error::Unavailable);
        }
        self.port.answer_tool(&id, &result.unwrap_or_else(cancelled_result))
    }

    #[cfg(test)]
    pub(in crate::bridge_codex) fn hold_work_for_fixture(&mut self) {
        let Work { kind, result } = self.work.take().unwrap();
        self.work = Some(Work {
            kind,
            result: Box::pin(async move {
                std::future::pending::<()>().await;
                result.await
            }),
        });
    }
}

fn cancelled_result() -> ToolResult {
    ToolResult {
        content_items: vec![ToolContent::InputText {
            text: "tool request cancelled".into(),
        }],
        success: false,
    }
}

pub(super) async fn cancellation_due(deadline: Option<Instant>) {
    match deadline {
        Some(due) if Instant::now() < due => tokio::time::sleep_until(due).await,
        Some(_) => (),
        None => std::future::pending().await,
    }
}

pub(super) async fn completed(work: &mut Option<Work>) -> Option<ToolResult> {
    match work {
        Some(work) => work.result.as_mut().await,
        None => std::future::pending().await,
    }
}
