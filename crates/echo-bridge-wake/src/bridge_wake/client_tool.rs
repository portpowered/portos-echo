//! A function tool of the voice's own on a Realtime API (v2) call: its spec and the work one call
//! runs. The timers and the voice build them; the call engine (`bridge_codex`) offers and runs them.
use echo_agent_api::ToolSpec;
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};

pub type Output = Pin<Box<dyn Future<Output = String> + Send>>;
/// One call's run: its arguments as the model sent them (a JSON string), to
/// the output text the model reads.
pub type Run = Arc<dyn Fn(String, Option<Arc<()>>) -> Output + Send + Sync>;

/// A function tool of the voice's own.
#[derive(Clone)]
pub struct ClientTool {
    name: String,
    /// The Realtime API function tool object the start sends.
    spec: Value,
    run: Run,
}

impl ClientTool {
    pub fn new<F, R>(spec: ToolSpec, run: F) -> Self
    where
        F: Fn(String) -> R + Send + Sync + 'static,
        R: Future<Output = String> + Send + 'static,
    {
        Self::scoped(spec, move |arguments, _| run(arguments))
    }

    pub fn scoped<F, R>(spec: ToolSpec, run: F) -> Self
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

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The function tool object the start sends.
    #[must_use]
    pub fn spec(&self) -> &Value {
        &self.spec
    }

    /// The work one call runs, shared with the task that runs it.
    #[must_use]
    pub fn runner(&self) -> Run {
        Arc::clone(&self.run)
    }

    #[cfg(any(test, feature = "fake"))]
    pub async fn tool_output(&self, arguments: String) -> String {
        (self.run)(arguments, None).await
    }

    #[cfg(any(test, feature = "fake"))]
    pub async fn scoped_output(&self, arguments: String, token: Arc<()>) -> String {
        (self.run)(arguments, Some(token)).await
    }
}
