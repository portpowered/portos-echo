//! Muse authority is bound to a native handoff, turn and live Wyoming run.
mod muse_work;
use crate::{Error, bridge_muse::Access, bridge_trace::Trace};
use echo_agent_api::{AgentBackend, Task};
use echo_codex::codex_protocol::{ToolContent, ToolResult};
use echo_contracts::ids::DelegationId;
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};
use tokio::{sync::oneshot, time::Instant};

pub(crate) struct MuseTool {
    backend: Arc<dyn MuseBackend>,
    trace: Trace,
    run: Option<Run>,
    access: Option<Access>,
}

struct Run {
    id: String,
    deadline: Instant,
    turn: Option<String>,
    handoff: Option<DelegationId>,
    pending: Option<DelegationId>,
}

impl MuseTool {
    /// `backend` is the bridge's Muse link (`bridge_muse::Muse`).
    pub(crate) fn new(backend: Arc<dyn MuseBackend>, trace: Trace, access: Option<Access>) -> Self {
        Self {
            backend,
            trace,
            run: None,
            access,
        }
    }

    pub(super) fn start_run(&mut self, deadline: Instant) -> Result<(), Error> {
        self.run = self.trace.current_run()?.map(|id| Run {
            id,
            deadline,
            turn: None,
            handoff: None,
            pending: None,
        });
        Ok(())
    }

    pub(super) fn finish_run(&mut self) {
        self.run = None;
    }

    pub(super) fn handoff(&mut self, id: DelegationId) {
        if let Some(run) = &mut self.run {
            if run.turn.is_some() && run.handoff.is_none() {
                run.handoff = Some(id);
            } else if run.pending.is_none() {
                run.pending = Some(id);
            }
        }
    }

    pub(super) fn start_turn(&mut self, turn: &str) {
        if let Some(run) = &mut self.run {
            run.turn = Some(turn.into());
            run.handoff = run.pending.take();
        }
    }

    pub(super) fn finish_turn(&mut self) {
        if let Some(run) = &mut self.run {
            run.turn = None;
            run.handoff = None;
        }
    }

    pub(super) fn invocation(&self, turn: &str) -> Option<Invocation<dyn MuseBackend>> {
        if self.access.as_ref().is_some_and(|access| !access.allows()) {
            return None;
        }
        let run = self.run.as_ref().filter(|run| run.turn.as_deref() == Some(turn))?;
        Some(Invocation {
            backend: self.backend.clone(),
            trace: self.trace.clone(),
            run: run.id.clone(),
            deadline: run.deadline,
            delegation: run.handoff.clone()?,
        })
    }
}

pub(super) struct Invocation<B: ?Sized> {
    backend: Arc<B>,
    trace: Trace,
    run: String,
    deadline: Instant,
    delegation: DelegationId,
}

pub(super) async fn invoke<B: MuseBackend + ?Sized>(
    invocation: Option<Invocation<B>>,
    args: &Value,
    mut stop: oneshot::Receiver<()>,
) -> ToolResult {
    let Some(Invocation {
        backend,
        trace,
        run,
        deadline,
        delegation,
    }) = invocation
    else {
        return reply("tool request refused", false);
    };
    let Some(request) = request(args) else {
        return reply("tool request refused", false);
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() || stop.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return reply("tool request cancelled", false);
    }
    let task = Task {
        delegation_id: delegation,
        instructions: request.into(),
        context: Value::Null,
        deadline_seconds: remaining
            .as_secs()
            .saturating_add(u64::from(remaining.subsec_nanos() > 0)),
        // Required by the existing Muse wire. The service does not enforce this field.
        max_tool_calls: 8,
    };
    backend.execute_task(task, &run, trace, stop).await
}

/// The Muse service a tool call hands its task to (ADR 0056): the in-process Muse link in the bridge, or any other
/// `AgentBackend`, such as a test's held backend.
pub(crate) trait MuseBackend: Send + Sync {
    /// Run one admitted task to the tool's answer.
    fn execute_task<'a>(
        &'a self,
        task: Task,
        run: &'a str,
        trace: Trace,
        stop: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = ToolResult> + 'a>>;
}

impl<B: AgentBackend + Send + Sync> MuseBackend for B {
    fn execute_task<'a>(
        &'a self,
        task: Task,
        run: &'a str,
        trace: Trace,
        stop: oneshot::Receiver<()>,
    ) -> Pin<Box<dyn Future<Output = ToolResult> + 'a>> {
        Box::pin(async move {
            match muse_work::execute(self, task, run, trace, stop).await {
                Ok(Some(result)) => reply(&result.text, result.success()),
                Ok(None) => reply("tool request cancelled", false),
                Err(_) => reply(crate::bridge_muse::UNAVAILABLE, false),
            }
        })
    }
}

fn request(args: &Value) -> Option<&str> {
    let object = args.as_object().filter(|object| object.len() == 1)?;
    let text = object.get("request")?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

fn reply(text: &str, success: bool) -> ToolResult {
    ToolResult {
        content_items: vec![ToolContent::InputText { text: text.into() }],
        success,
    }
}

#[cfg(test)]
pub(in crate::bridge_codex) mod tests;
