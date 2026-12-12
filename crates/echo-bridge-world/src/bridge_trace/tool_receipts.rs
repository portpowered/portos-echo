//! Legacy dispatch receipts plus bounded native completion observation.
use super::Trace;
use crate::Error;
use echo_codex::codex_protocol::{RequestId, ToolCall, ToolResult, TurnInterrupt};
use echo_delegation::codex_dispatch::Catalog;
use serde_json::json;
use std::sync::Mutex;

/// One configured Port OS host per process. The lock orders ordinals with the
/// unchanged attempt records, even when admitted calls complete out of order.
pub struct PortosReceipts {
    trace: Trace,
    server: String,
    attempts: Mutex<u64>,
}

impl PortosReceipts {
    #[must_use]
    pub fn new(trace: Trace, server: String) -> Self {
        Self {
            trace,
            server,
            attempts: Mutex::new(0),
        }
    }

    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn catalog(&self, count: usize) -> Result<(), Error> {
        self.trace.clone().record(
            "mcp.tools_list.completed",
            None,
            json!({"server":self.server,"outcome":"success","count":count}),
        )
    }

    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn attempt(&self, name: &str, key: &str) -> Result<u64, Error> {
        let mut attempts = self.attempts.lock().map_err(|_| Error::Trace)?;
        let ordinal = attempts.checked_add(1).ok_or(Error::Trace)?;
        self.trace.clone().tool_attempt(name, key)?;
        *attempts = ordinal;
        Ok(ordinal)
    }

    // Only the outcome crosses this boundary; no arguments, result or key.
    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn complete(&self, name: &str, ordinal: u64, success: bool) -> Result<(), Error> {
        self.trace.clone().record(
            "mcp.tool.completed",
            None,
            json!({"server":self.server,"name":name,
                "outcome":if success { "success" } else { "error" },"attempt_count":ordinal}),
        )
    }
}

pub struct ToolTrace {
    trace: Trace,
    names: Vec<(String, String)>,
    native: super::native_delegation::Native,
    pending: std::collections::BTreeMap<RequestId, serde_json::Value>,
    urls: Option<super::Seen>,
}

impl ToolTrace {
    pub fn server(&mut self, server: Option<&str>) {
        self.native.server = server.map(str::to_owned);
    }

    /// The device connections' names, set at each call's start: their tools'
    /// rows keep structure only, like every `ChatGPT` connector's (`is_connection_namespace`).
    pub fn connections(&mut self, names: std::collections::BTreeSet<String>) {
        self.native.connections = names;
    }

    /// A call-start row outside any run. A failed write never fails the call.
    pub fn note(&mut self, event: &str, fields: serde_json::Value) {
        let _ = self.trace.record(event, None, fields);
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn connection_names(&self) -> &std::collections::BTreeSet<String> {
        &self.native.connections
    }

    /// Hand the URLs in this call's connection results to the screen, which
    /// refuses them as pictures until the runner turn ends.
    pub fn connector_urls(&mut self, urls: Option<super::Seen>) {
        if let Some(urls) = &urls {
            urls.clear();
        }
        self.urls = urls;
    }

    fn screen_urls(&self, method: &str, params: &serde_json::Value) {
        let Some(urls) = &self.urls else { return };
        if method == "turn/completed" {
            urls.clear();
        } else if method == "item/completed"
            && super::native_tools::connection(&params["item"], &self.native.connections).is_some()
        {
            urls.record(super::native_tools::parts(&params["item"]).1);
        }
    }

    #[must_use]
    pub fn new(trace: Trace, catalog: &Catalog) -> Self {
        Self {
            native: super::native_delegation::Native::new(trace.clone()),
            pending: std::collections::BTreeMap::new(),
            urls: None,
            trace,
            names: catalog
                .tools()
                .iter()
                .filter_map(|tool| {
                    catalog
                        .resolve(&tool.name)
                        .map(|name| (tool.name.clone(), name.to_owned()))
                })
                .collect(),
        }
    }

    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn notification(&mut self, method: &str, params: &serde_json::Value) -> Result<(), Error> {
        self.screen_urls(method, params);
        let pending = self.pending.iter().find(|(_, request)| {
            request["threadId"] == params["threadId"]
                && request["turnId"] == params["turnId"]
                && request["item"]["id"] == params["item"]["id"]
        });
        let mut observed = params.clone();
        if let Some((_, request)) = pending
            && observed["item"].get("arguments").is_none()
        {
            observed["item"]["arguments"] = request["item"]["arguments"].clone();
        }
        self.native
            .tool(method, &observed, &self.names, pending.map(|(id, _)| id))?;
        self.native.notification(method, params)
    }

    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn close(&mut self, outcome: &str, reason: Option<&str>) -> Result<(), Error> {
        self.native.close(outcome, reason)
    }

    pub fn timeout(&mut self, turn: &str) {
        self.native.timeout(turn);
    }

    /// # Errors
    /// `Error::Decode` for a call or turn that does not decode; `Error::Trace` when the row cannot be written.
    pub fn interrupt(&mut self, event: &str, turn: &TurnInterrupt) -> Result<(), Error> {
        if !valid(&turn.thread_id) || !valid(&turn.turn_id) {
            return Err(Error::Decode);
        }
        let run = self.trace.current_run()?;
        self.trace.record(
            event,
            run.as_deref(),
            json!({"thread_id":turn.thread_id,"turn_id":turn.turn_id}),
        )
    }

    /// # Errors
    /// `Error::Decode` for a call or turn that does not decode; `Error::Trace` when the row cannot be written.
    pub fn request(&mut self, id: &RequestId, call: &ToolCall) -> Result<(), Error> {
        let Some((_, name)) = self.names.iter().find(|(alias, _)| alias == &call.tool) else {
            // Unknown model-supplied names are never diagnostic vocabulary.
            return Ok(());
        };
        if ![&call.thread_id, &call.turn_id, &call.call_id]
            .into_iter()
            .all(|id| valid(id))
            || matches!(id, RequestId::Text(text) if !valid(text))
        {
            return Err(Error::Decode);
        }
        let run = self.trace.current_run()?;
        self.trace.record(
            "item/tool/call",
            run.as_deref(),
            json!({
                "name":name,"thread_id":call.thread_id,"turn_id":call.turn_id,"call_id":call.call_id,"request_id":id
            }),
        )?;
        // A content-free row counts the bytes the model sent; they are never written.
        let arguments = if super::native_tools::content_free_local(name) {
            call.arguments.clone()
        } else {
            let mut payload = serde_json::Map::new();
            payload.insert("request".into(), call.arguments.clone());
            super::delegation_payload::prepare(&mut payload, self.trace.payloads)?;
            payload.remove("request").unwrap_or_default()
        };
        let params = json!({"threadId":call.thread_id,"turnId":call.turn_id,"item":{
            "type":"dynamicToolCall","id":call.call_id,"tool":call.tool,"arguments":arguments}});
        self.native.tool("item/started", &params, &self.names, None)?;
        if self.pending.len() >= 1024 {
            return Err(Error::Trace);
        }
        self.pending.entry(id.clone()).or_insert(params);
        Ok(())
    }

    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn answer(&mut self, id: &RequestId, result: &ToolResult) -> Result<(), Error> {
        let Some(mut params) = self.pending.remove(id) else {
            return Ok(());
        };
        let declined = !result.success && result.content_items.iter().any(|content| {
            matches!(content, echo_codex::codex_protocol::ToolContent::InputText { text }
                if matches!(text.as_str(), "tool request denied" | "tool request refused" | "tool authorization required"))
        });
        params["item"]["status"] = if result.success {
            "completed"
        } else if declined {
            "declined"
        } else {
            "failed"
        }
        .into();
        params["item"]["success"] = result.success.into();
        params["item"]["contentItems"] = serde_json::to_value(&result.content_items).map_err(|_| Error::Trace)?;
        self.image(id, &params, result.success)?;
        self.native.tool("item/completed", &params, &self.names, Some(id))
    }

    /// A result that hands the model an image leaves one row with each image's
    /// media type and size, for direct voice calls as well as delegations.
    fn image(&mut self, id: &RequestId, params: &serde_json::Value, success: bool) -> Result<(), Error> {
        let item = &params["item"];
        let images = super::delegation_payload::images(&item["contentItems"]);
        if images.is_empty() {
            return Ok(());
        }
        let name = self
            .names
            .iter()
            .find(|(alias, _)| item["tool"] == alias.as_str())
            .map(|(_, name)| name.as_str());
        let run = self.trace.current_run()?;
        self.trace.record(
            "item/tool/image",
            run.as_deref(),
            json!({"name":name,"thread_id":params["threadId"],"turn_id":params["turnId"],"call_id":item["id"],
                "request_id":id,"success":success,"images":images}),
        )
    }
}

impl Trace {
    /// Only the validated prompt selector enters this receipt, never its text.
    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn agent_prompt(&mut self, tool: &str, which: Option<&str>, bytes: u64, result: &str) -> Result<(), Error> {
        let run = self.current_run()?;
        self.record(
            "agent.tool",
            run.as_deref(),
            json!({"tool":tool,"which":which,"bytes":bytes,"result":result}),
        )
    }

    /// Record the host attempt after bridge policy/consent, before MCP execution.
    /// The length-prefixed dispatcher key supplies exact correlation without args.
    /// # Errors
    /// `Error::Trace` when the trace cannot be written.
    pub fn tool_attempt(&mut self, name: &str, key: &str) -> Result<(), Error> {
        let mut remaining = key;
        let thread = take_id(&mut remaining)?;
        let turn = take_id(&mut remaining)?;
        let call = take_id(&mut remaining)?;
        if !remaining.is_empty() || !valid(name) {
            return Err(Error::Trace);
        }
        let run = self.current_run()?;
        self.record(
            "tools/call",
            run.as_deref(),
            json!({
                "name":name,"thread_id":thread,"turn_id":turn,"call_id":call
            }),
        )
    }
}

fn take_id<'a>(remaining: &mut &'a str) -> Result<&'a str, Error> {
    let (prefix, text) = remaining.split_once(':').ok_or(Error::Trace)?;
    let length: usize = prefix.parse().map_err(|_| Error::Trace)?;
    if length.to_string() != prefix {
        return Err(Error::Trace);
    }
    let id = text.get(..length).filter(|id| valid(id)).ok_or(Error::Trace)?;
    *remaining = text.get(length..).ok_or(Error::Trace)?;
    Ok(id)
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

#[cfg(test)]
mod tests;
