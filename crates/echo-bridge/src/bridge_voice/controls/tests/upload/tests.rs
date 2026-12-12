//! T3 component tests through the runner catalog, dispatcher and session host.
#[path = "peer.rs"]
mod peer;

use super::super::{
    tool_policy::Policy,
    voice_tools::{Mcp, Session, Tools},
};
use crate::{
    bridge_notes::Local,
    bridge_runtime::bridge_screen::Screen,
    bridge_trace::{ToolTrace, Trace},
    bridge_wake::upload,
    media::MediaFiles,
};
use axum::{body::Body, http::StatusCode};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use echo_codex::codex_protocol::{RequestId, ToolCall, ToolContent};
use echo_config::BridgeConfig;
use echo_delegation::codex_dispatch::Dispatcher;
use peer::{Observed, Peer, Reply};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::SystemTime,
};

const BYTES: &[u8] = b"Z7mQ";
const TARGET: &str = "/fixture-upload?sig=fixture-query";
const HEADER: &str = "fixture-header";
const DENIED: &str = "tool request denied";
const FAILED: &str = "tool execution failed";

struct Runner {
    dispatcher: Dispatcher<Session<Local<Policy<Mcp>>>>,
    receipts: ToolTrace,
    root: tempfile::TempDir,
    sequence: i64,
}

impl Runner {
    async fn new(ca: Option<reqwest::Certificate>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut config =
            BridgeConfig::from_toml_str(include_str!("../../../../../../../examples/bridge.example.toml")).unwrap();
        config.mcp.server.clear();
        config.home = Some(echo_config::HomeConfig {
            dir: root.path().into(),
            agent_tools: echo_config::AgentTools::default(),
        });
        config.audit.log_dir = root.path().join("audit");
        let mut trace = Trace::open(&root.path().join("trace"), "api_key")
            .unwrap()
            .with_payloads(true);
        let screen = Screen::bind(None).await.unwrap();
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let catalog = tools.catalog().await.unwrap();
        let receipts = ToolTrace::new(trace.clone(), &catalog);
        let (session, _wiring) = tools.session_parts().unwrap();
        let session = if let Some(ca) = ca {
            session.with_upload(Some(upload::Upload::new(root.path().into(), Some(trace)).with_ca(ca)))
        } else {
            session
        };
        let mut dispatcher = Dispatcher::new(session, catalog, "thread".into()).unwrap();
        dispatcher.start_turn("thread", "turn").unwrap();
        Self {
            dispatcher,
            receipts,
            root,
            sequence: 0,
        }
    }

    fn workspace(&self) -> PathBuf {
        let workspace = self.root.path().join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let path = workspace.join("fixture.bin");
        std::fs::write(&path, BYTES).unwrap();
        path
    }

    async fn call(&mut self, args: Value) -> (bool, String) {
        self.sequence += 1;
        let id = RequestId::Number(self.sequence);
        let call = ToolCall {
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            call_id: format!("call-{}", self.sequence),
            tool: "upload_file".into(),
            arguments: args,
            namespace: None,
        };
        self.receipts.request(&id, &call).unwrap();
        let result = self.dispatcher.dispatch(&call).await;
        self.receipts.answer(&id, &result).unwrap();
        assert_eq!(result.content_items.len(), 1, "expected one receipt");
        let text = result.content_items.into_iter().find_map(|item| match item {
            ToolContent::InputText { text } => Some(text),
            _ => None,
        });
        (result.success, text.unwrap())
    }

    fn raw_trace(&self) -> String {
        std::fs::read_to_string(self.root.path().join("trace")).unwrap()
    }
}

fn assert_part(observed: &Observed, field: &str, file: &Path, mime: &str, header: Option<&str>, bytes: &[u8]) {
    assert_eq!(observed.method, "POST");
    assert_eq!(observed.uri.path_and_query().unwrap().as_str(), TARGET);
    let found = observed
        .headers
        .get_all("x-fixture")
        .iter()
        .map(|value| value.to_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(found, header.into_iter().collect::<Vec<_>>());
    let content_type = observed.headers["content-type"].to_str().unwrap();
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
    let part = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{}\"\r\nContent-Type: {mime}\r\n\r\n",
        file.file_name().unwrap().to_str().unwrap()
    );
    let close = format!("\r\n--{boundary}--\r\n");
    assert_eq!(observed.body, [part.as_bytes(), bytes, close.as_bytes()].concat());
}

fn receipt(status: u16, body: &str) -> (bool, String) {
    (true, json!({"status": status, "body": body}).to_string())
}

fn rows(raw: &str, event: &str) -> Vec<Value> {
    raw.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

fn output(values: &str) {
    writeln!(std::io::stdout(), "{values}").unwrap();
}

#[tokio::test]
async fn uploads_multipart_with_headers() {
    let mut peer = Peer::start(Reply::Complete(StatusCode::CREATED, Body::from(r#"{"ok":true}"#), None)).await;
    let mut runner = Runner::new(Some(peer.ca.clone())).await;
    let photo = MediaFiles::new(runner.root.path())
        .save_photo(BYTES, SystemTime::UNIX_EPOCH)
        .unwrap();
    let result = runner
        .call(
            json!({"path":photo.file,"upload_url":format!("{}{}", peer.origin, TARGET),
        "headers":{"x-fixture": HEADER}}),
        )
        .await;
    assert_eq!(result, receipt(201, r#"{"ok":true}"#));
    assert_part(
        &peer.requests.try_recv().unwrap(),
        "file",
        &photo.file,
        "image/jpeg",
        Some(HEADER),
        BYTES,
    );
    assert_eq!(peer.connections.load(Ordering::SeqCst), 1);
    assert!(peer.requests.try_recv().is_err());
    output(
        "POSTs=1 parts=1 field=file basename=saved-photo MIME=image/jpeg bytes=4 header=fixture-header status=201 body={\"ok\":true}",
    );
}

#[tokio::test]
async fn upload_file_workspace() {
    let mut overlap = vec![b'.'; 48];
    overlap.extend_from_slice(b"download");
    let state = r#"{"state":"uploaded"}"#;
    for (status, response, bytes) in [
        (StatusCode::NO_CONTENT, "", BYTES),
        (StatusCode::CREATED, state, overlap.as_slice()),
    ] {
        let mut peer = Peer::start(Reply::Complete(status, Body::from(response), None)).await;
        let mut runner = Runner::new(Some(peer.ca.clone())).await;
        let file = runner.workspace();
        std::fs::write(&file, bytes).unwrap();
        let result = runner
            .call(json!({"path":"workspace/fixture.bin","upload_url":format!("{}{}", peer.origin, TARGET),"field":"asset"}))
            .await;
        assert_eq!(result, receipt(status.as_u16(), response));
        assert_part(
            &peer.requests.try_recv().unwrap(),
            "asset",
            &file,
            "application/octet-stream",
            None,
            bytes,
        );
        assert_eq!(peer.connections.load(Ordering::SeqCst), 1);
        assert!(peer.requests.try_recv().is_err());
    }
    output(
        "POSTs=1 parts=1 field=asset basename=fixture.bin MIME=application/octet-stream custom_headers=0 each; bytes=4 status=204 body_bytes=0; bytes=56 status=201 body.state=uploaded with source overlap=load",
    );
}

#[tokio::test]
async fn non_https_refused() {
    let peer = Peer::start(Reply::Disconnect).await;
    let mut runner = Runner::new(Some(peer.ca.clone())).await;
    let file = runner.workspace();
    let url = peer.origin.replacen("https", "http", 1);
    assert_eq!(
        runner.call(json!({"path":file,"upload_url":url})).await,
        (false, DENIED.into())
    );
    assert_eq!(peer.connections.load(Ordering::SeqCst), 0);
    assert_eq!(rows(&runner.raw_trace(), "media.uploaded").len(), 0);
    output("http refused connections=0 media.uploaded=0");
}

#[tokio::test]
async fn path_outside_roots_refused() {
    let peer = Peer::start(Reply::Disconnect).await;
    let mut runner = Runner::new(Some(peer.ca.clone())).await;
    let workspace = runner.workspace().parent().unwrap().to_owned();
    let outside = runner.root.path().join("outside.bin");
    std::fs::write(&outside, BYTES).unwrap();
    let link = workspace.join("link");
    let dir_link = workspace.join("dir-link");
    let hard_link = workspace.join("hard-link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    std::os::unix::fs::symlink(runner.root.path(), &dir_link).unwrap();
    std::fs::hard_link(&outside, &hard_link).unwrap();
    for path in [
        outside,
        workspace.join("../outside.bin"),
        link,
        dir_link.join("outside.bin"),
        hard_link,
        workspace.join("absent"),
        workspace,
    ] {
        assert_eq!(
            runner.call(json!({"path":path,"upload_url":peer.origin})).await,
            (false, DENIED.into())
        );
    }
    assert_eq!(peer.connections.load(Ordering::SeqCst), 0);
    assert_eq!(rows(&runner.raw_trace(), "media.uploaded").len(), 0);
    output(
        "outside, traversal, symlink, directory symlink, hard link, missing and directory refused; connections=0 media.uploaded=0",
    );
}

#[tokio::test]
async fn upload_file_http_outcomes() {
    let redirected = Peer::start(Reply::Disconnect).await;
    let mut redirect = Peer::start(Reply::Complete(
        StatusCode::TEMPORARY_REDIRECT,
        Body::empty(),
        Some(redirected.origin.clone()),
    ))
    .await;
    let mut runner = Runner::new(Some(redirect.ca.clone())).await;
    let file = runner.workspace();
    assert_eq!(
        runner.call(json!({"path":file,"upload_url":redirect.origin})).await,
        receipt(307, "")
    );
    assert_eq!(redirect.requests.try_recv().unwrap().method, "POST");
    assert_eq!(redirect.connections.load(Ordering::SeqCst), 1);
    assert_eq!(redirected.connections.load(Ordering::SeqCst), 0);

    let prefix = format!("\"{}", "a".repeat(16382));
    let body = peer::chunked(vec![prefix.clone().into_bytes(), "日本語\"".as_bytes().to_vec()]);
    let mut large = Peer::start(Reply::Complete(StatusCode::UNPROCESSABLE_ENTITY, body, None)).await;
    let mut runner = Runner::new(Some(large.ca.clone())).await;
    let file = runner.workspace();
    assert_eq!(
        runner.call(json!({"path":file,"upload_url":large.origin})).await,
        receipt(422, &prefix)
    );
    assert_eq!(large.requests.try_recv().unwrap().method, "POST");
    assert_eq!(large.connections.load(Ordering::SeqCst), 1);
    output(
        "redirect status=307 original_POSTs=1 redirected_connections=0; status=422 original_POSTs=1 UTF8_body_bytes=16383",
    );
}

#[tokio::test]
async fn upload_file_transport_failures() {
    for (ca_trusted, requests) in [(false, 0), (true, 1)] {
        let mut peer = Peer::start(Reply::Disconnect).await;
        let mut runner = Runner::new(ca_trusted.then(|| peer.ca.clone())).await;
        let file = runner.workspace();
        assert_eq!(
            runner.call(json!({"path":file,"upload_url":peer.origin})).await,
            (false, FAILED.into())
        );
        assert_eq!(usize::from(peer.requests.try_recv().is_ok()), requests);
        assert_eq!(peer.connections.load(Ordering::SeqCst), 1);
        assert_eq!(rows(&runner.raw_trace(), "media.uploaded").len(), 0);
    }
    for cancel in [false, true] {
        let mut peer = Peer::start(Reply::Hold).await;
        let mut runner = Runner::new(Some(peer.ca.clone())).await;
        let file = runner.workspace();
        {
            let mut work = Box::pin(runner.call(json!({"path":file,"upload_url":peer.origin})));
            tokio::select! {
                received = peer.requests.recv() => assert_eq!(received.unwrap().method, "POST"),
                result = &mut work => panic!("unexpected early completion {result:?}"),
            }
            if !cancel {
                tokio::time::pause();
                tokio::time::advance(upload::DEADLINE).await;
                assert_eq!(work.await, (false, "tool deadline exceeded".into()));
                tokio::time::resume();
            }
        }
        peer.released.acquire().await.unwrap().forget();
        assert_eq!(peer.connections.load(Ordering::SeqCst), 1);
        assert!(peer.requests.try_recv().is_err());
        assert_eq!(rows(&runner.raw_trace(), "media.uploaded").len(), 0);
    }
    output(
        "untrusted POSTs=0; disconnect, paused deadline and cancellation initial_POSTs=1 retries=0 media.uploaded=0",
    );
}

#[tokio::test]
async fn trace_has_no_url() {
    const LATE: &str = "R8fK";
    const OFFSET: usize = 16 * 1024 - 2;
    let mut fixture = vec![0xfa; OFFSET];
    fixture[..BYTES.len()].copy_from_slice(BYTES);
    fixture.extend_from_slice(LATE.as_bytes());
    let encoded = STANDARD.encode(LATE);
    let hex = hex::encode(LATE);
    let reflected = r#"{"path":"\/fixture-upload","query":"fixture-\u0071uery",
        "header":"fixture-\u0068eader","literal":"fixture-header","raw":"Z7mQ","encoded":"data:image/jpeg;base64,WjdtUQ==",
        "hex":"5a376d51","bytes":[90, 55, 109, 81],"kept":"ok""#;
    let late_bytes = &fixture[OFFSET - 1..];
    let late_latin1: String = late_bytes[..4].iter().copied().map(char::from).collect();
    let late = json!({"late":format!("echo: {LATE}."), "late_wrapped":format!("echo=({LATE})"),
        "late_b64":encoded, "late_hex":hex, "late_array":late_bytes, "late_latin1":format!("echo: {late_latin1}!")});
    let reflected = format!("{reflected},{}", &late.to_string()[1..]);
    let mut peer = Peer::start(Reply::Complete(StatusCode::CREATED, Body::from(reflected), None)).await;
    let mut runner = Runner::new(Some(peer.ca.clone())).await;
    let photo = MediaFiles::new(runner.root.path())
        .save_photo(&fixture, SystemTime::UNIX_EPOCH)
        .unwrap();
    runner
        .receipts
        .notification(
            "thread/realtime/itemAdded",
            &json!({"threadId":"thread","item":{"type":"handoff_request","handoff_id":"handoff"}}),
        )
        .unwrap();
    runner
        .receipts
        .notification("turn/started", &json!({"turn":{"id":"turn"}}))
        .unwrap();
    let (success, text) = runner
        .call(json!({"path":photo.file,"upload_url":format!("{}{}", peer.origin, TARGET), "headers":{"x-fixture":HEADER}}))
        .await;
    assert!(success);
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["status"], 201);
    let body: Value = serde_json::from_str(answer["body"].as_str().unwrap()).unwrap();
    assert_eq!(
        body,
        json!({"path":"", "query":"", "header":"", "literal":"", "raw":"", "encoded":"", "hex":"", "bytes":[],
        "late":"", "late_wrapped":"", "late_b64":"", "late_hex":"", "late_array":[], "late_latin1":"", "kept":"ok"})
    );
    assert_eq!(
        peer.requests
            .try_recv()
            .unwrap()
            .body
            .windows(fixture.len())
            .filter(|part| *part == fixture.as_slice())
            .count(),
        1
    );
    let basename = photo.file.file_name().unwrap().to_str().unwrap();
    assert_private_trace(&runner.raw_trace(), fixture.len(), &[basename, LATE, &encoded, &hex]);
    output(&format!(
        "media.uploaded=1 host=127.0.0.1 bytes={} status=201 native_content_free=true punctuated_reflections=0 receipt_reflections=0 late_source_offset={OFFSET} body.kept=ok",
        fixture.len()
    ));
}

fn assert_private_trace(trace: &str, length: usize, markers: &[&str]) {
    for marker in ["/fixture-upload", "fixture-query", HEADER, "Z7mQ", "WjdtUQ", "5a376d51"]
        .into_iter()
        .chain(markers.iter().copied())
    {
        assert!(!trace.contains(marker));
    }
    let uploads = rows(trace, "media.uploaded");
    assert_eq!(uploads.len(), 1);
    assert_eq!(
        uploads[0],
        json!({"event":"media.uploaded","host":"127.0.0.1","bytes":length,"status":201,
        "elapsed_ms":uploads[0]["elapsed_ms"],"provider_auth_mode":"api_key"})
    );
    let tools = rows(trace, "delegation.tool");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "upload_file");
    assert_eq!(tools[0]["content_free"], true);
    assert!(tools[0].get("request").is_none());
    assert!(tools[0].get("response").is_none());
}
