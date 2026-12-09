//! The voice's own function tools on a Realtime API (v2) call (owner,
//! 2026-12-08): a face or a gesture without a hand-off. The start names them
//! as `clientTools`; Codex appends them to the session's tools and ignores
//! calls to them, so the call runs them from its `oai-events` channel. A
//! finished `function_call` item (`response.output_item.done`) whose name is
//! one of them runs once, and its output goes back as a
//! `function_call_output` item. No `response.create` follows: the tool's
//! effect is the answer, so the voice adds no words after it. A malformed
//! call gets an error output from the tool; nothing here ends the call.
use super::Realtime;
use crate::bridge_codex::MediaCall;
use echo_agent_api::ToolSpec;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};
use tokio::io::{AsyncRead, AsyncWrite};

type Output = Pin<Box<dyn Future<Output = String> + Send>>;
/// One call's run: its arguments as the model sent them (a JSON string), to
/// the output text the model reads.
type Run = Arc<dyn Fn(String) -> Output + Send + Sync>;

/// Calls still running when another arrives; any more are not run.
const RUNNING: usize = 8;

/// A function tool of the voice's own.
#[derive(Clone)]
pub(crate) struct ClientTool {
    name: String,
    /// The Realtime API function tool object the start sends.
    spec: Value,
    run: Run,
}

impl ClientTool {
    pub(crate) fn new<F, R>(spec: ToolSpec, run: F) -> Self
    where
        F: Fn(String) -> R + Send + Sync + 'static,
        R: Future<Output = String> + Send + 'static,
    {
        Self {
            spec: json!({"type": "function", "name": spec.name, "description": spec.description,
                "parameters": spec.input_schema}),
            name: spec.name,
            run: Arc::new(move |arguments| -> Output { Box::pin(run(arguments)) }),
        }
    }

    /// The function tool object the start sends.
    #[cfg(test)]
    pub(crate) fn spec(&self) -> &Value {
        &self.spec
    }
}

/// What a realtime (v2) start offers beyond Codex's own tools.
#[derive(Clone, Default)]
pub(in crate::bridge_codex) struct Client {
    tools: Vec<ClientTool>,
    /// The camera view's newest frame, which each hand-off carries.
    handoff_image: Option<String>,
}

impl Client {
    pub(in crate::bridge_codex) fn specs(&self) -> Vec<Value> {
        self.tools.iter().map(|tool| tool.spec.clone()).collect()
    }

    pub(in crate::bridge_codex) fn handoff_image(&self) -> Option<&str> {
        self.handoff_image.as_deref()
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: echo_media::MediaPeer> MediaCall<'_, R, W, P> {
    /// Offer a realtime (v2) call these tools of the voice's own; a GPT-Live
    /// (v3) start offers none.
    #[must_use]
    pub(crate) fn with_client_tools(mut self, tools: Vec<ClientTool>) -> Self {
        self.call.client.tools = tools;
        self
    }

    /// The camera view's newest frame, which Codex attaches to each hand-off
    /// of a realtime (v2) call while the file is fresh.
    pub(crate) fn handoff_image(&mut self, path: Option<&std::path::Path>) {
        self.call.client.handoff_image = path.and_then(std::path::Path::to_str).map(str::to_owned);
    }
}

impl Realtime {
    pub(in crate::bridge_codex) fn with_tools(mut self, client: &Client) -> Self {
        self.tools.clone_from(&client.tools);
        self
    }

    /// Whether `name` is a tool the call runs itself.
    pub(super) fn runs(&self, name: &Value) -> bool {
        self.tools.iter().any(|tool| name.as_str() == Some(tool.name.as_str()))
    }

    /// Run a finished call to one of the voice's own tools; its output goes
    /// back on the channel. Any other item is Codex's or the model's own.
    pub(super) fn client_call(&mut self, item: &Value) {
        while self.running.try_join_next().is_some() {}
        let call_id = item["call_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control));
        let tool = self.tools.iter().find(|tool| item["name"] == tool.name.as_str());
        let (Some(call_id), Some(tool), Some(events)) = (call_id, tool, self.events.clone()) else {
            return;
        };
        if item["type"] != "function_call" || self.running.len() >= RUNNING {
            return;
        }
        let (run, call_id) = (tool.run.clone(), call_id.to_owned());
        // A malformed call's arguments still reach the tool, which answers with an error.
        let arguments = item["arguments"].as_str().unwrap_or_default().to_owned();
        self.running.spawn(async move {
            let output = run(arguments).await;
            let item = json!({"type": "conversation.item.create",
                "item": {"type": "function_call_output", "call_id": call_id, "output": output}});
            // A full or closed channel loses the output; the call goes on.
            let _ = events.send_event(item.to_string()).await;
        });
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
