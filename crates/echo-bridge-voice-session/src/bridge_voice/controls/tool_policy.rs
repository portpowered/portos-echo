//! The sole canonical MCP effect boundary, independent of model intent.
//! World's tools reducer admits each effect before the journal write,
//! authorizes it only after a written reservation and records its
//! completion. This service keeps the journal file, approvals and the effect.
use super::tool_ledger::{Ledger, Opened};
use crate::{
    bridge_presentation::Presentation,
    bridge_screen::approval::Approvals,
    bridge_world::{Controller, EffectLease},
};
use echo_agent_api::{ToolError, ToolHost, ToolResult, ToolSpec};
use echo_core_api::{EffectOutcome, Reservation};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
};

pub(crate) struct Policy<H>(Arc<State<H>>);

struct State<H> {
    host: H,
    allowed: HashSet<String>,
    ledger: Mutex<Ledger>,
    approvals: Approvals,
    presentation: Presentation,
    world: Arc<Controller>,
}

impl<H> Policy<H> {
    pub fn new(
        host: H,
        allowed: &[String],
        directory: &Path,
        approvals: Approvals,
        presentation: Presentation,
    ) -> Result<Self, ToolError> {
        Ok(Self(Arc::new(State {
            host,
            allowed: allowed.iter().cloned().collect(),
            ledger: Mutex::new(Ledger::open(directory)?),
            approvals,
            presentation,
            world: crate::bridge_world::current(),
        })))
    }

    /// What opening the reservation ledger repaired.
    #[must_use]
    pub fn ledger_opened(&self) -> Opened {
        match self.0.ledger.lock() {
            Ok(ledger) => ledger.opened(),
            Err(_) => Opened::default(),
        }
    }
}

impl<H> Clone for Policy<H> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<H: ToolHost + Send + Sync> ToolHost for Policy<H> {
    async fn list_tools(&self) -> Result<Vec<ToolSpec>, ToolError> {
        self.0.host.list_tools().await
    }

    async fn call_tool(&self, name: &str, args: Value, key: &str) -> Result<ToolResult, ToolError> {
        let this = &self.0;
        if !this.allowed.contains(name) || !args.is_object() {
            return Err(ToolError::Denied);
        }
        let mut lease = EffectLease::reserve(this.world.clone()).ok_or(ToolError::Denied)?;
        let written = match this.ledger.lock() {
            Ok(mut ledger) => ledger.reserve(key),
            Err(_) => Err(ToolError::Transport),
        };
        let receipt = match &written {
            Ok(()) => Reservation::Written,
            Err(ToolError::Denied) => Reservation::Duplicate,
            Err(_) => Reservation::Failed,
        };
        let run = lease.reserved(receipt);
        written?;
        if !run {
            return Err(ToolError::Denied);
        }
        if name == "test.requires_approval" && !this.approvals.request(&this.presentation).await.unwrap_or(false) {
            lease.complete(EffectOutcome::Denied);
            return Err(ToolError::Denied);
        }
        let result = Box::pin(this.host.call_tool(name, args, key)).await;
        lease.complete(match &result {
            Ok(result) if result.is_error => EffectOutcome::ToolError,
            Ok(_) => EffectOutcome::Succeeded,
            Err(ToolError::Denied) => EffectOutcome::Denied,
            Err(_) => EffectOutcome::Failed,
        });
        let result = result?;
        if let Some((state, deadline)) =
            echo_bridge_world::bridge_screen::emotion::decode(name, &result.content, result.is_error)
        {
            this.presentation
                .emotion(state, deadline)
                .map_err(|_| ToolError::Transport)?;
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "tool_policy_tests.rs"]
mod tests;
