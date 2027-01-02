//! App-server tool dispatch without a model client, process or Live socket.
//!
//! The single IO owner admits matching turn notifications, polls this work
//! alongside IO/media, and writes the returned result under the original RPC
//! request ID. It must deliver `interrupt` when daily admission is refused.
//! Dropping a dispatch future never permits its call ID to execute again.
//! The supplied `ToolHost` still owns confirmation policy and MCP authorization;
//! catalog discovery and model intent cannot grant consent.
mod catalog;
#[cfg(test)]
mod tests;
pub use catalog::Catalog;

use echo_agent_api::{ToolError, ToolHost};
use echo_codex::codex_protocol::{ToolCall, ToolContent, ToolResult, TurnInterrupt};
use portos_inference::dispatch::{AdmissionError, TurnGuard};
use std::future::Future;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DispatchError {
    #[error("invalid tool dispatch configuration")]
    Configuration,
    #[error("invalid tool catalog")]
    Catalog,
    #[error("stale or duplicate tool request")]
    Stale,
    #[error("delegated turn budget exhausted")]
    Budget,
    #[error("tool request refused")]
    Refused,
}

/// Retain this counter across call generations. The owner supplies UTC day.
/// Check admission before bridge-owned model work. App-server-owned turns also
/// need a correlated interrupt when their observed admission is refused.
pub struct DailyBudget {
    cap: u64,
    day: Option<u64>,
    used: u64,
}

impl DailyBudget {
    #[must_use]
    pub fn new(cap: u64) -> Self {
        Self {
            cap,
            day: None,
            used: 0,
        }
    }

    /// # Errors
    /// Refuses an exhausted day or a clock moving to an earlier day.
    pub fn admit(&mut self, day: u64) -> Result<(), DispatchError> {
        self.check(day)?;
        self.used += 1;
        Ok(())
    }

    /// Check new-call admission without spending a delegated-turn allowance.
    /// # Errors
    /// Refuses an exhausted day or a clock moving to an earlier day.
    pub fn check(&mut self, day: u64) -> Result<(), DispatchError> {
        if self.day.is_some_and(|previous| day < previous) {
            return Err(DispatchError::Budget);
        }
        if self.day != Some(day) {
            self.day = Some(day);
            self.used = 0;
        }
        if self.used >= self.cap {
            return Err(DispatchError::Budget);
        }
        Ok(())
    }
}

impl From<AdmissionError> for DispatchError {
    fn from(error: AdmissionError) -> Self {
        match error {
            AdmissionError::Configuration => Self::Configuration,
            AdmissionError::Stale => Self::Stale,
            AdmissionError::Budget => Self::Budget,
        }
    }
}

/// One instance per thread/process generation; never transfer it to a restart.
pub struct Dispatcher<H> {
    host: H,
    catalog: Catalog,
    turns: TurnGuard,
}

impl<H: ToolHost> Dispatcher<H> {
    /// # Errors
    /// Invalid thread identity.
    pub fn new(host: H, catalog: Catalog, thread: String) -> Result<Self, DispatchError> {
        Ok(Self {
            host,
            catalog,
            turns: TurnGuard::new(thread, 1024)?,
        })
    }

    /// Bind a matching turn once.
    /// The IO owner must check daily admission and interrupt a refused turn.
    /// # Errors
    /// Invalid/foreign/duplicate turns, unfinished work or generation capacity.
    pub fn start_turn(&mut self, thread: &str, turn: &str) -> Result<(), DispatchError> {
        self.turns.start_turn(thread, turn).map_err(Into::into)
    }

    /// Complete only the active turn; stale completion cannot clear newer work.
    /// # Errors
    /// A foreign thread/turn is never treated as current completion.
    pub fn finish_turn(&mut self, thread: &str, turn: &str) -> Result<(), DispatchError> {
        self.turns.finish_turn(thread, turn).map_err(Into::into)
    }

    /// Refuse the active turn before any tool effect and interrupt it once.
    pub fn refuse_budget(&mut self) -> Option<TurnInterrupt> {
        let (thread, turn) = self.turns.interrupt()?;
        Some(TurnInterrupt {
            thread_id: thread.to_owned(),
            turn_id: turn.to_owned(),
        })
    }

    /// Execute at most one authorized attempt; never retry ambiguous effects.
    /// A matching server request ID remains the IO owner's responsibility.
    /// This future must be polled alongside IO, not block its event reader.
    pub async fn dispatch(&mut self, call: &ToolCall) -> ToolResult {
        let (name, key) = match self.admit(call) {
            Ok(admitted) => admitted,
            Err(error) => return failed(&error.to_string()),
        };
        match Box::pin(self.host.call_tool(&name, call.arguments.clone(), &key)).await {
            Ok(result) => ToolResult {
                content_items: content_items(&result.content),
                success: !result.is_error,
            },
            Err(error) => failed(tool_error(&error)),
        }
    }

    /// Reserve a bridge-local operation using the same admission and replay
    /// protection as MCP. The returned work can outlive this dispatcher borrow.
    pub fn dispatch_local<F, Effect>(
        &mut self,
        call: ToolCall,
        name: &str,
        effect: Effect,
    ) -> impl Future<Output = ToolResult> + use<H, F, Effect>
    where
        F: Future<Output = ToolResult>,
        Effect: FnOnce(serde_json::Value) -> F,
    {
        let admission = self.admit(&call).and_then(|(admitted, _)| {
            if admitted == name {
                Ok(())
            } else {
                Err(DispatchError::Refused)
            }
        });
        async move {
            match admission {
                Ok(()) => effect(call.arguments).await,
                Err(error) => failed(&error.to_string()),
            }
        }
    }

    fn admit(&mut self, call: &ToolCall) -> Result<(String, String), DispatchError> {
        // Reserve even refused/cancelled requests, so they cannot be replayed.
        let key = self.turns.reserve(&call.thread_id, &call.turn_id, &call.call_id)?;
        if call.namespace.is_some() || !call.arguments.is_object() {
            return Err(DispatchError::Refused);
        }
        let name = self.catalog.resolve(&call.tool).ok_or(DispatchError::Refused)?;
        Ok((name.to_owned(), key))
    }
}

/// MCP content as model input. A result with an `image` block reaches the
/// model as images: each `text` block becomes its text, each `image` block a
/// `data:` URL and any other block its JSON. A result without an image keeps
/// the single serialized text it has always had.
fn content_items(content: &serde_json::Value) -> Vec<ToolContent> {
    let Some(blocks) = content
        .as_array()
        .filter(|blocks| blocks.iter().any(|block| block["type"] == "image"))
    else {
        return vec![ToolContent::InputText {
            text: content.to_string(),
        }];
    };
    blocks
        .iter()
        .map(|block| match block["type"].as_str() {
            Some("text") if block["text"].is_string() => ToolContent::InputText {
                text: block["text"].as_str().unwrap_or_default().to_owned(),
            },
            Some("image") => image_url(block).map_or_else(
                || ToolContent::InputText {
                    text: r#"{"type":"image","omitted":"invalid image block"}"#.into(),
                },
                |image_url| ToolContent::InputImage { image_url },
            ),
            _ => ToolContent::InputText {
                text: block.to_string(),
            },
        })
        .collect()
}

/// The `data:` URL of a well-formed base64 image block.
fn image_url(block: &serde_json::Value) -> Option<String> {
    let mime = block["mimeType"].as_str()?;
    let subtype = mime.strip_prefix("image/")?;
    let data = block["data"].as_str()?;
    let token = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
    };
    let base64 = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
    };
    (token(subtype) && base64(data)).then(|| format!("data:{mime};base64,{data}"))
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn failed(text: &str) -> ToolResult {
    ToolResult {
        content_items: vec![ToolContent::InputText { text: text.into() }],
        success: false,
    }
}

fn tool_error(error: &ToolError) -> &'static str {
    match error {
        ToolError::Denied => "tool request denied",
        ToolError::Unauthorized => "tool authorization required",
        ToolError::Timeout => "tool deadline exceeded",
        ToolError::Transport | ToolError::Server(_) => "tool execution failed",
    }
}
