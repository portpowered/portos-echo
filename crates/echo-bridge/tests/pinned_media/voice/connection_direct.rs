//! T3 gate spike for MCP connections (plan Task 1): a connection's tools are
//! called directly through the pinned app server, on a delegated thread with
//! `approvalPolicy` never, a read-only sandbox and no shell, exec or patch.
//! `approve` calls each tool once; `writes` refuses the destructive tool
//! without asking the client. Steps 3 and 5 (live-thread additions) record
//! only. Each case's observation goes to stderr and, on CI, the step summary.
use super::*;
use echo_codex::codex_supervisor::Supervisor;
use echo_spoof_mcp::{Options, Spoof};
use fake::{Fake, Script};
pub(super) mod fake;
pub(super) mod host;

const SPOOF: &str = "mcp__spoof";
const APPS: &str = "mcp__codex_apps__spoof_mail";
const FORBIDDEN: [&str; 3] = ["shell", "exec", "exec_command"];
/// The pinned release declares `apply_patch` from its model catalog on every
/// thread, today's product threads included; the read-only sandbox keeps it
/// inert (`tools/native_extras.rs`). It must not appear anywhere else.
const PATCH: &str = "apply_patch";
const BOTH: [&str; 2] = ["echo", "requires_approval"];

#[tokio::test]
async fn t3_pinned_connection_tool_is_called_directly() {
    if run_isolated(module_path!(), "t3_pinned_connection_tool_is_called_directly").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(approve_then_writes(false)))
        .await
        .unwrap();
}

#[tokio::test]
async fn t3_pinned_codex_apps_tool_is_called_directly() {
    if run_isolated(module_path!(), "t3_pinned_codex_apps_tool_is_called_directly").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(approve_then_writes(true)))
        .await
        .unwrap();
}

#[tokio::test]
async fn t3_pinned_reload_adds_connection_to_live_thread() {
    if run_isolated(module_path!(), "t3_pinned_reload_adds_connection_to_live_thread").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(reload_live()))
        .await
        .unwrap();
}

#[tokio::test]
async fn t3_pinned_codex_apps_refresh_adds_tools_to_live_thread() {
    if run_isolated(module_path!(), "t3_pinned_codex_apps_refresh_adds_tools_to_live_thread").await {
        return;
    }
    tokio::time::timeout(Duration::from_secs(25), Box::pin(apps_live()))
        .await
        .unwrap();
}

/// One loopback peer serves every case of a test: the isolated probe's proxy
/// port can be bound once.
async fn approve_then_writes(apps: bool) {
    let fake = Fake::start().await;
    let approve = case(&fake, apps, "approve").await;
    assert_direct(&approve, apps);
    assert_eq!(approve["calls"], json!(["test.echo", "test.requires_approval"]));
    assert!(output(&approve, "call-one-0").contains("connection echo"), "{approve}");
    let writes = case(&fake, apps, "writes").await;
    assert_direct(&writes, apps);
    // The read-only tool still runs; the destructive one never reaches the server.
    assert_eq!(writes["calls"], json!(["test.echo"]));
    let refusal = output(&writes, "call-one-1");
    assert!(
        !refusal.is_empty() && !refusal.contains("approval_required"),
        "{writes}"
    );
}

/// Launch with the connection configured, run turn `one` calling both tools.
async fn case(fake: &Fake, apps: bool, mode: &str) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let spoof = Spoof::start(Options::default()).await.unwrap();
    let namespace = if apps { APPS } else { SPOOF };
    let extra = if apps {
        fake.apps(spoof.url(), true);
        vec![
            (
                "chatgpt_base_url".to_owned(),
                format!("\"{}/backend-api\"", fake.backend),
            ),
            (
                "apps._default.default_tools_approval_mode".to_owned(),
                format!("\"{mode}\""),
            ),
        ]
    } else {
        vec![("mcp_servers.spoof".to_owned(), server(&spoof, mode))]
    };
    fake.script(Script {
        namespace: namespace.to_owned(),
        turns: vec![("one", BOTH.to_vec())],
    });
    let overrides = host::overrides(&fake.origin, apps, namespace, extra);
    let mut codex = host::launch(directory.path(), apps, overrides).await;
    let io = codex.io().unwrap();
    let thread = host::start_thread(io, namespace).await;
    let mut requests = Vec::new();
    let turn = host::turn(io, &thread, "one", &mut requests).await;
    let observed = finish(
        fake,
        &spoof,
        &mut codex,
        json!({"turn":turn["status"], "requests":requests, "items":turn["toolItems"]}),
    )
    .await;
    spoof.shutdown().await.unwrap();
    let observed = json!({"case":format!("{namespace} {mode}"), "observed":observed});
    record(&observed);
    observed["observed"].clone()
}

fn server(spoof: &Spoof, mode: &str) -> String {
    format!("{{url=\"{}\",default_tools_approval_mode=\"{mode}\"}}", spoof.url())
}

/// Merge the spoof's calls and the fake's observations, then stop the generation.
async fn finish(fake: &Fake, spoof: &Spoof, codex: &mut Supervisor, mut observed: Value) -> Value {
    let calls: Vec<String> = spoof
        .snapshot()
        .unwrap()
        .calls
        .into_iter()
        .map(|call| call.name)
        .collect();
    observed["calls"] = json!(calls);
    if let (Some(target), Value::Object(seen)) = (observed.as_object_mut(), fake.take()) {
        target.extend(seen);
    }
    codex.shutdown().await.unwrap();
    observed
}

/// The four gate points every approve or writes case must hold.
fn assert_direct(observed: &Value, apps: bool) {
    let namespace = if apps { APPS } else { SPOOF };
    let first = &observed["responses"][0]["listing"][namespace];
    for want in BOTH {
        let mut listed = first.as_array().into_iter().flatten().filter_map(Value::as_str);
        assert!(
            listed.any(|name| name.ends_with(want)),
            "{namespace} lacks {want}: {observed}"
        );
    }
    let requests = observed["requests"].as_array().unwrap();
    assert!(requests.iter().all(|method| method == "item/tool/call"), "{observed}");
    for response in observed["responses"].as_array().unwrap() {
        for (key, names) in response["listing"].as_object().unwrap() {
            let names = names.as_array().unwrap().iter().filter_map(Value::as_str);
            for name in names.chain([key.as_str()]) {
                assert!(!FORBIDDEN.contains(&name), "{name} listed: {observed}");
                assert!(name != PATCH || key == "functions", "{key}.{name} listed: {observed}");
            }
        }
    }
    assert_eq!(observed["turn"], "completed", "{observed}");
    assert_eq!(observed["external"], 0, "{observed}");
    assert_items(observed, apps);
}

/// The trace reads a connection call as an `mcpToolCall` item whose
/// `mcp__{server}` is a connection namespace (Task 13).
fn assert_items(observed: &Value, apps: bool) {
    let server = if apps { "codex_apps" } else { "spoof" };
    let items = observed["items"].as_array().unwrap();
    assert!(!items.is_empty(), "{observed}");
    for item in items {
        assert_eq!(
            (&item["type"], &item["server"]),
            (&json!("mcpToolCall"), &json!(server)),
            "{observed}"
        );
    }
}

/// The text the model got back for one call, or empty if it got nothing.
fn output(observed: &Value, call: &str) -> String {
    observed["responses"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|response| response["outputs"].as_array().cloned().unwrap_or_default())
        .find(|output| output["call_id"] == call)
        .map_or_default(|output| output["output"].to_string())
}

/// Step 3: a server written by `config/batchWrite` and reloaded reaches a
/// thread that started without it. Recorded, not asserted.
async fn reload_live() {
    let fake = Fake::start().await;
    let directory = tempfile::tempdir().unwrap();
    let spoof = Spoof::start(Options::default()).await.unwrap();
    fake.script(Script {
        namespace: SPOOF.to_owned(),
        turns: vec![("one", vec!["echo"]), ("two", vec!["echo"])],
    });
    let overrides = host::overrides(&fake.origin, false, SPOOF, Vec::new());
    let mut codex = host::launch(directory.path(), false, overrides).await;
    let io = codex.io().unwrap();
    let thread = host::start_thread(io, SPOOF).await;
    let mut requests = Vec::new();
    let one = host::turn(io, &thread, "one", &mut requests).await;
    let edit = json!({"keyPath":"mcp_servers.spoof","mergeStrategy":"upsert",
        "value":{"url":spoof.url(),"default_tools_approval_mode":"approve"}});
    let write = host::call(io, "config/batchWrite", &json!({"edits":[edit]})).await;
    let reload = host::call(io, "config/mcpServer/reload", &Value::Null).await;
    let two = host::turn(io, &thread, "two", &mut requests).await;
    let observed = json!({"turns":[one["status"], two["status"]], "requests":requests,
        "batch_write":outcome(write), "reload":outcome(reload)});
    let observed = finish(&fake, &spoof, &mut codex, observed).await;
    spoof.shutdown().await.unwrap();
    record(&json!({"case":"step3 reload", "adds_tools":adds(&observed, SPOOF), "observed":observed}));
}

/// Step 5: `codex_apps` lists nothing at `thread/start`; tools added later and
/// `app/installed {forceRefresh}` reach the live thread. Recorded, not asserted.
async fn apps_live() {
    let fake = Fake::start().await;
    let directory = tempfile::tempdir().unwrap();
    let spoof = Spoof::start(Options::default()).await.unwrap();
    fake.apps(spoof.url(), false);
    fake.script(Script {
        namespace: APPS.to_owned(),
        turns: vec![("one", vec!["echo"]), ("two", vec!["echo"])],
    });
    let extra = vec![
        (
            "chatgpt_base_url".to_owned(),
            format!("\"{}/backend-api\"", fake.backend),
        ),
        (
            "apps._default.default_tools_approval_mode".to_owned(),
            "\"approve\"".to_owned(),
        ),
    ];
    let overrides = host::overrides(&fake.origin, true, APPS, extra);
    let mut codex = host::launch(directory.path(), true, overrides).await;
    let io = codex.io().unwrap();
    let thread = host::start_thread(io, APPS).await;
    let mut requests = Vec::new();
    let one = host::turn(io, &thread, "one", &mut requests).await;
    fake.serve_apps(true);
    let refresh = host::call(io, "app/installed", &json!({"threadId":thread,"forceRefresh":true})).await;
    let two = host::turn(io, &thread, "two", &mut requests).await;
    let observed = json!({"turns":[one["status"], two["status"]], "requests":requests,
        "app_installed":outcome(refresh)});
    let observed = finish(&fake, &spoof, &mut codex, observed).await;
    spoof.shutdown().await.unwrap();
    record(&json!({"case":"step5 apps refresh", "adds_tools":adds(&observed, APPS), "observed":observed}));
}

fn outcome(result: Result<Value, String>) -> Value {
    result.map_or_else(|error| json!({"error":error}), |value| json!({"ok":value}))
}

/// Whether turn `two` listed the namespace and the spoof saw a call.
fn adds(observed: &Value, namespace: &str) -> bool {
    let listed = observed["responses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|response| response["marker"] == "two")
        .any(|response| response["listing"][namespace].is_array());
    listed && !observed["calls"].as_array().is_none_or(Vec::is_empty)
}

fn record(line: &Value) {
    let _ = writeln!(std::io::stderr(), "connection_direct {line}");
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = writeln!(file, "\nconnection_direct\n```json\n{line}\n```");
    }
}
