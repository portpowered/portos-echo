//! Observed pinned item shapes; wrapper items never imply nested effects.
//! Connection tools, screen rendering and uploads keep structure only.
use super::delegation_payload::{content_free, is_connection_namespace};
use crate::Error;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tokio::time::Instant;

/// The runner tool whose arguments can carry a connected service's content.
const SCREEN_RENDER: &str = "screen_render";

pub(super) fn content_free_local(name: &str) -> bool {
    matches!(name, SCREEN_RENDER | crate::bridge_wake::upload::NAME) || crate::bridge_wake::cron::NAMES.contains(&name)
}

#[derive(Default)]
pub(super) struct Tools {
    starts: HashMap<String, Instant>,
    finished: HashSet<String>,
    pub counts: BTreeMap<&'static str, u64>,
}

impl Tools {
    pub fn supports(item: &Value, names: &[(String, String)]) -> bool {
        identity(item, names).is_some()
    }

    pub fn observe(
        &mut self,
        method: &str,
        item: &Value,
        names: &[(String, String)],
        connections: &BTreeSet<String>,
    ) -> Result<Option<Value>, Error> {
        let Some(id) = item["id"].as_str().filter(|id| valid(id)) else {
            return Ok(None);
        };
        let Some((kind, name)) = identity(item, names) else {
            return Ok(None);
        };
        if self.finished.contains(id) {
            return Ok(None);
        }
        if self.starts.len() + self.finished.len() >= 1024 && !self.starts.contains_key(id) {
            return Err(Error::Trace);
        }
        if method == "item/started" {
            self.starts.entry(id.into()).or_insert_with(Instant::now);
            return Ok(None);
        }
        if method != "item/completed" {
            return Ok(None);
        }
        let Some(status) = status(item) else { return Ok(None) };
        let mut fields = json!({"item_id":id,"kind":kind,"name":name,"status":status});
        if let Some(duration) = item["durationMs"].as_u64().or_else(|| {
            self.starts
                .get(id)
                .map(|start| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
        }) {
            fields["duration_ms"] = duration.into();
        }
        if let Some(namespace) = connection(item, connections) {
            let (arguments, result) = parts(item);
            content_free(&mut fields, Some(&namespace), arguments, result);
        } else if content_free_local(&name) {
            let (arguments, result) = parts(item);
            content_free(&mut fields, None, arguments, result);
        } else {
            payloads(&mut fields, item);
        }
        if kind == "mcp"
            && let Some(server) = item["server"].as_str().filter(|server| valid(server))
        {
            fields["server"] = server.into();
        }
        self.starts.remove(id);
        self.finished.insert(id.into());
        *self.counts.entry(kind).or_default() += 1;
        Ok(Some(fields))
    }
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

fn identity(item: &Value, names: &[(String, String)]) -> Option<(&'static str, String)> {
    match item["type"].as_str()? {
        "webSearch" => Some(("web_search", "web_search".into())),
        "functionCallOutput" => function_identity(item, names),
        "dynamicToolCall" => {
            let alias = item["tool"].as_str()?;
            let (_, name) = names.iter().find(|(candidate, _)| candidate == alias)?;
            Some((local_kind(name), name.clone()))
        }
        "mcpToolCall" => Some(("mcp", item["tool"].as_str().filter(|name| valid(name))?.into())),
        "commandExecution" => Some(("command", "command".into())),
        // Codex's own tools from the 4.1 table (B2): a patch, an image read
        // through the exec role, and a subagent operation by its tool name.
        "fileChange" => Some(("file", "apply_patch".into())),
        "imageView" => Some(("image", "view_image".into())),
        "collabAgentToolCall" => Some(("subagent", item["tool"].as_str().filter(|name| valid(name))?.into())),
        _ => None,
    }
}

fn function_identity(item: &Value, names: &[(String, String)]) -> Option<(&'static str, String)> {
    let name = item["name"].as_str().filter(|name| valid(name))?;
    let namespace = item["namespace"].as_str().unwrap_or("");
    let qualified = if namespace.is_empty() {
        name.into()
    } else {
        format!("{namespace}.{name}")
    };
    if !valid(&qualified) || wrapper(&qualified) {
        return None;
    }
    if qualified == "web.run" {
        return Some(("web_search", qualified));
    }
    if (namespace.is_empty() || namespace == "functions")
        && let Some((_, original)) = names.iter().find(|(alias, _)| alias == name)
    {
        return Some((local_kind(original), original.clone()));
    }
    Some(("function", qualified))
}

/// The connection namespace an item's tool belongs to: an `mcpToolCall`'s
/// server as `mcp__<server>`, or a function output's own namespace.
pub(super) fn connection(item: &Value, connections: &BTreeSet<String>) -> Option<String> {
    let namespace = match item["type"].as_str()? {
        "mcpToolCall" => format!("mcp__{}", item["server"].as_str().filter(|server| valid(server))?),
        "functionCallOutput" => item["namespace"]
            .as_str()
            .filter(|namespace| valid(namespace))?
            .to_owned(),
        _ => return None,
    };
    is_connection_namespace(&namespace, connections).then_some(namespace)
}

/// An item's arguments and its result (or its error, when it has no result).
pub(super) fn parts(item: &Value) -> (&Value, &Value) {
    let result = match item["type"].as_str() {
        Some("mcpToolCall") if item["result"].is_null() => &item["error"],
        Some("mcpToolCall") => &item["result"],
        Some("dynamicToolCall") => &item["contentItems"],
        Some("functionCallOutput") => &item["output"],
        _ => &Value::Null,
    };
    (&item["arguments"], result)
}

fn wrapper(name: &str) -> bool {
    matches!(
        name.strip_prefix("functions.").unwrap_or(name),
        "exec" | "wait" | "request_user_input_async"
    ) || matches!(
        name,
        "clock.sleep" | "clock.curr_time" | "clock__sleep" | "clock__curr_time"
    )
}

fn local_kind(name: &str) -> &'static str {
    match name {
        "prompt_read" | "prompt_write" | "ask_muse" => "agent",
        "extend_session"
        | "end_session"
        | "screen_render"
        | "screen_close"
        | "screen_control"
        | "show_emotion"
        | "list_emotes"
        | "get_emote"
        | "save_emote"
        | "remove_emote"
        | "play_audio"
        | "stop_audio"
        | crate::bridge_wake::upload::NAME => "home",
        name if crate::bridge_wake::cron::NAMES.contains(&name) => "home",
        _ => "mcp",
    }
}

fn status(item: &Value) -> Option<&'static str> {
    match item["status"].as_str() {
        Some("completed") if item["success"] == false => Some("failed"),
        Some("completed") => Some("completed"),
        Some("failed") => Some("failed"),
        Some("declined") => Some("declined"),
        None if matches!(
            item["type"].as_str(),
            Some("webSearch" | "functionCallOutput" | "imageView")
        ) =>
        {
            Some("completed")
        }
        _ => None,
    }
}

fn payloads(fields: &mut Value, item: &Value) {
    match item["type"].as_str() {
        Some("webSearch") => {
            fields["request"] = json!({"query":item["query"],"action":item["action"]});
            if let Some(results) = item["results"].as_array() {
                fields["result_count"] = results.len().into();
                fields["response"] = json!({"results":results});
            }
        }
        Some("dynamicToolCall") => {
            fields["request"] = item["arguments"].clone();
            fields["response"] = json!({"contentItems":item["contentItems"],"success":item["success"]});
        }
        Some("mcpToolCall") => {
            fields["request"] = item["arguments"].clone();
            fields["response"] = json!({"result":item["result"],"error":item["error"]});
        }
        Some("commandExecution") => {
            fields["request"] = json!({"command":item["command"],"cwd":item["cwd"]});
            fields["response"] = json!({"output":item["aggregatedOutput"],"exit_code":item["exitCode"]});
        }
        Some("functionCallOutput") => {
            fields["response"] = item["output"].clone();
            if let Some(arguments) = item.get("arguments") {
                fields["request"] = arguments.clone();
            }
        }
        // Paths and change kinds only: a patch's diff is file content.
        Some("fileChange") => {
            let changes = item["changes"].as_array().map_or_else(Vec::new, |changes| {
                changes
                    .iter()
                    .map(|change| json!({"path":change["path"],"kind":change["kind"]["type"]}))
                    .collect()
            });
            fields["request"] = json!({"changes":changes});
        }
        Some("imageView") => fields["request"] = json!({"path":item["path"]}),
        Some("collabAgentToolCall") => {
            fields["request"] = json!({"model":item["model"]});
            fields["response"] = json!({"receiver_thread_ids":item["receiverThreadIds"]});
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn delegation_trace_tools_keep_status_duration_aliases_and_exact_counts() {
        let names = vec![
            ("test_echo__c1".into(), "test.echo".into()),
            ("prompt_read".into(), "prompt_read".into()),
        ];
        let none = BTreeSet::new();
        let mut tools = Tools::default();
        let cases = [
            (
                json!({"type":"dynamicToolCall","tool":"test_echo__c1","arguments":{"query":"seed"},"status":"failed","success":false}),
                "mcp",
                "test.echo",
                "failed",
            ),
            (
                json!({"type":"dynamicToolCall","tool":"prompt_read","status":"completed","success":true}),
                "agent",
                "prompt_read",
                "completed",
            ),
            (
                json!({"type":"mcpToolCall","tool":"test.wait","server":"spoof","status":"failed","error":{"message":"seed failure"},"durationMs":17}),
                "mcp",
                "test.wait",
                "failed",
            ),
            (
                json!({"type":"commandExecution","command":"fixture","status":"declined"}),
                "command",
                "command",
                "declined",
            ),
            (
                json!({"type":"functionCallOutput","name":"web.run","output":"seed"}),
                "web_search",
                "web.run",
                "completed",
            ),
        ];
        for (index, (mut item, kind, name, status)) in cases.into_iter().enumerate() {
            item["id"] = format!("item-{index}").into();
            assert!(tools.observe("item/started", &item, &names, &none).unwrap().is_none());
            tokio::time::advance(std::time::Duration::from_millis(7)).await;
            let row = tools.observe("item/completed", &item, &names, &none).unwrap().unwrap();
            assert_eq!(row["kind"], kind);
            assert_eq!(row["name"], name);
            assert_eq!(row["status"], status);
            assert_eq!(row["duration_ms"], if index == 2 { 17 } else { 7 });
            if index == 2 {
                assert_eq!(row["server"], "spoof");
                assert_eq!(row["response"]["error"]["message"], "seed failure");
            }
            assert!(tools.observe("item/completed", &item, &names, &none).unwrap().is_none());
        }
        assert_eq!(
            serde_json::to_value(tools.counts).unwrap(),
            json!({"mcp":2,"agent":1,"command":1,"web_search":1})
        );
    }

    #[test]
    fn delegation_trace_codex_tools_keep_paths_and_threads_without_content() {
        let none = BTreeSet::new();
        let mut tools = Tools::default();
        let patch = json!({"id":"p","type":"fileChange","status":"completed","changes":[
            {"path":"/home/workspace/hello.txt","kind":{"type":"add"},"diff":"+synthetic content"}]});
        let row = tools.observe("item/completed", &patch, &[], &none).unwrap().unwrap();
        assert_eq!(
            row,
            json!({"item_id":"p","kind":"file","name":"apply_patch","status":"completed",
                "request":{"changes":[{"path":"/home/workspace/hello.txt","kind":"add"}]}})
        );
        let image = json!({"id":"i","type":"imageView","path":"/home/workspace/pixel.png"});
        let row = tools.observe("item/completed", &image, &[], &none).unwrap().unwrap();
        assert_eq!(
            row,
            json!({"item_id":"i","kind":"image","name":"view_image","status":"completed",
                "request":{"path":"/home/workspace/pixel.png"}})
        );
        let spawn = json!({"id":"s","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed",
            "senderThreadId":"parent","receiverThreadIds":["child"],"prompt":"synthetic prompt",
            "model":"gpt-6.1-sol","agentsStates":{}});
        let row = tools.observe("item/completed", &spawn, &[], &none).unwrap().unwrap();
        assert_eq!(
            row,
            json!({"item_id":"s","kind":"subagent","name":"spawnAgent","status":"completed",
                "request":{"model":"gpt-6.1-sol"},"response":{"receiver_thread_ids":["child"]}})
        );
        let failed = json!({"id":"f","type":"fileChange","status":"failed","changes":[]});
        let row = tools.observe("item/completed", &failed, &[], &none).unwrap().unwrap();
        assert_eq!(row["status"], "failed");
        assert_eq!(row["request"], json!({"changes":[]}));
        let running = json!({"id":"r","type":"collabAgentToolCall","tool":"wait","status":"inProgress"});
        assert!(tools.observe("item/completed", &running, &[], &none).unwrap().is_none());
        assert_eq!(
            serde_json::to_value(tools.counts).unwrap(),
            json!({"file":2,"image":1,"subagent":1})
        );
    }

    #[test]
    fn delegation_trace_tools_do_not_invent_wrappers_counts_durations_or_sources() {
        let none = BTreeSet::new();
        let mut tools = Tools::default();
        for item in [
            json!({"id":"a","type":"dynamicToolCall","tool":"functions.exec","status":"completed"}),
            json!({"id":"b","type":"functionCallOutput","name":"functions.exec","output":{}}),
            json!({"id":"c","type":"webSearch","status":"inProgress"}),
            json!({"id":"unsafe\nid","type":"webSearch"}),
        ] {
            assert!(tools.observe("item/completed", &item, &[], &none).unwrap().is_none());
        }
        assert_eq!(tools.counts.len(), 0);
        let row = tools
            .observe(
                "item/completed",
                &json!({"id":"s","type":"webSearch","query":"seed"}),
                &[],
                &none,
            )
            .unwrap()
            .unwrap();
        assert!(row.get("duration_ms").is_none());
        assert!(row.get("result_count").is_none());
        assert!(row.get("source_count").is_none());
        assert!(row.get("response").is_none());
        assert_eq!(row["request"], json!({"query":"seed","action":null}));
        assert_eq!(tools.counts["web_search"], 1);
    }

    #[test]
    fn delegation_trace_function_outputs_recover_local_identity_and_exclude_wrappers() {
        let names = [
            ("test_echo__c1".into(), "test.echo".into()),
            ("prompt_read".into(), "prompt_read".into()),
            ("end_session".into(), "end_session".into()),
            ("show_emotion".into(), "show_emotion".into()),
            ("save_emote".into(), "save_emote".into()),
        ];
        let none = BTreeSet::new();
        let mut tools = Tools::default();
        for (index, (name, namespace, kind, original)) in [
            ("test_echo__c1", "functions", "mcp", "test.echo"),
            ("prompt_read", "functions", "agent", "prompt_read"),
            ("end_session", "functions", "home", "end_session"),
            ("show_emotion", "functions", "home", "show_emotion"),
            ("save_emote", "functions", "home", "save_emote"),
            ("run", "web", "web_search", "web.run"),
            ("fixture_function", "fixture", "function", "fixture.fixture_function"),
        ]
        .into_iter()
        .enumerate()
        {
            let item = json!({"type":"functionCallOutput","id":format!("item-{index}"),
                "name":name,"namespace":namespace,"output":"synthetic-output"});
            let row = tools.observe("item/completed", &item, &names, &none).unwrap().unwrap();
            assert_eq!(row["kind"], kind);
            assert_eq!(row["name"], original);
            assert_eq!(row["response"], item["output"]);
            assert_eq!(row["status"], "completed");
            assert!(row.get("request").is_none());
            assert!(tools.observe("item/completed", &item, &names, &none).unwrap().is_none());
        }
        for (name, namespace) in [
            ("exec", "functions"),
            ("wait", "functions"),
            ("request_user_input_async", "functions"),
            ("sleep", "clock"),
            ("curr_time", "clock"),
        ] {
            let item = json!({"id":format!("{namespace}-{name}"),"type":"functionCallOutput",
                "name":name,"namespace":namespace,"output":{}});
            assert!(tools.observe("item/completed", &item, &names, &none).unwrap().is_none());
        }
        assert_eq!(
            serde_json::to_value(tools.counts).unwrap(),
            json!({"mcp":1,"agent":1,"home":3,"web_search":1,"function":1})
        );
    }
}
