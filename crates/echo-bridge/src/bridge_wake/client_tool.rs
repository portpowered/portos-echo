//! A function tool of the voice's own on a Realtime API (v2) call: its spec and the work one call
//! runs. The timers and the voice build them; the call engine (`bridge_codex`) offers and runs them.
use echo_agent_api::ToolSpec;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};

pub(crate) type Output = Pin<Box<dyn Future<Output = String> + Send>>;
/// One call's run: its arguments as the model sent them (a JSON string), to
/// the output text the model reads.
pub(crate) type Run = Arc<dyn Fn(String, Option<Arc<()>>) -> Output + Send + Sync>;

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
        Self::scoped(spec, move |arguments, _| run(arguments))
    }

    pub(crate) fn scoped<F, R>(spec: ToolSpec, run: F) -> Self
    where
        F: Fn(String, Option<Arc<()>>) -> R + Send + Sync + 'static,
        R: Future<Output = String> + Send + 'static,
    {
        Self {
            spec: json!({"type": "function", "name": spec.name, "description": spec.description,
                "parameters": spec.input_schema}),
            name: spec.name,
            run: Arc::new(move |arguments, token| -> Output { Box::pin(run(arguments, token)) }),
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// The function tool object the start sends.
    pub(crate) fn spec(&self) -> &Value {
        &self.spec
    }

    /// The work one call runs, shared with the task that runs it.
    pub(crate) fn runner(&self) -> Run {
        Arc::clone(&self.run)
    }

    #[cfg(test)]
    pub(crate) async fn tool_output(&self, arguments: String) -> String {
        (self.run)(arguments, None).await
    }

    #[cfg(test)]
    pub(crate) async fn scoped_output(&self, arguments: String, token: Arc<()>) -> String {
        (self.run)(arguments, Some(token)).await
    }
}
