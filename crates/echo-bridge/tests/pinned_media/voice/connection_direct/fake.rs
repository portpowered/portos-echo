//! One loopback peer for the gate spike: scripted Responses that call a case's
//! direct namespace, a `/backend-api` front whose `ps/mcp` forwards to the
//! spoof and marks its tools with a connector, and a refusing proxy that
//! counts anything bound for another host. Only synthetic content.
use serde_json::{Map, Value, json};
use std::{
    fmt::Write as _,
    net::Ipv4Addr,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const CONNECTOR: &str = "Spoof Mail";
const CONNECTOR_ID: &str = "connector_spoof_mail";
const LOOPBACK: &str = "http://127.0.0.1";
const ECHO_TEXT: &str = "connection echo";
const HEAD_LIMIT: usize = 16 * 1024;
const BODY_LIMIT: usize = 8 * 1024 * 1024;

/// The tools one turn calls in order, by name suffix within the case's namespace.
#[derive(Clone, Default)]
pub(super) struct Script {
    pub(super) namespace: String,
    pub(super) turns: Vec<(&'static str, Vec<&'static str>)>,
}

#[derive(Default)]
struct State {
    script: Script,
    responses: Vec<Value>,
    apps: Vec<String>,
    other: Vec<String>,
    external: usize,
    spoof: Option<String>,
    serve_apps: bool,
}

pub(super) struct Fake {
    /// Responses and the refusing proxy.
    pub(super) origin: String,
    /// `chatgpt_base_url`'s origin. A second port keeps the Responses provider
    /// off the `ChatGPT` bootstrap origin, so workspace routing never rewrites it.
    pub(super) backend: String,
    state: Arc<Mutex<State>>,
    tasks: [JoinHandle<()>; 2],
}

impl Fake {
    /// Bind the isolated probe's proxy port, so external traffic lands here too.
    pub(super) async fn start() -> Self {
        let port = std::env::var("ECHO_PINNED_MEDIA_PORT")
            .ok()
            .and_then(|port| port.parse().ok())
            .unwrap_or(0);
        let state = Arc::new(Mutex::new(State::default()));
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let (origin, front) = listen(port, &state, &http).await;
        let (backend, back) = listen(0, &state, &http).await;
        Self {
            origin,
            backend,
            state,
            tasks: [front, back],
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(super) fn script(&self, script: Script) {
        self.with(|state| state.script = script);
    }

    /// Front `ps/mcp` for this spoof; `serve` false lists no tools.
    pub(super) fn apps(&self, spoof: &str, serve: bool) {
        self.with(|state| {
            state.spoof = Some(spoof.to_owned());
            state.serve_apps = serve;
        });
    }

    pub(super) fn serve_apps(&self, serve: bool) {
        self.with(|state| state.serve_apps = serve);
    }

    /// Everything observed since the last take.
    pub(super) fn take(&self) -> Value {
        self.with(|state| {
            let observed = json!({"responses":state.responses, "apps_mcp":state.apps,
                "other":state.other, "external":state.external});
            state.responses.clear();
            state.apps.clear();
            state.other.clear();
            state.external = 0;
            observed
        })
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

type Reply = (&'static str, &'static str, Vec<u8>);

async fn listen(port: u16, state: &Arc<Mutex<State>>, http: &reqwest::Client) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.unwrap();
    let origin = format!("{LOOPBACK}:{}", listener.local_addr().unwrap().port());
    let (shared, http) = (state.clone(), http.clone());
    let task = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (state, http) = (shared.clone(), http.clone());
            tokio::spawn(async move { Box::pin(serve(socket, &state, &http)).await });
        }
    });
    (origin, task)
}

/// `ChatGPT` account bootstrap, as the pinned startup fixture answers it.
fn bootstrap(path: &str) -> Option<Reply> {
    let body = match path {
        "/backend-api/wham/accounts/check" => json!({"accounts":[{"id":"synthetic-local",
            "workspace_backend_origin":"https://chatgpt.com","account_routing_override":"NO_CONSTRAINT"}]}), // lint-rules: allow-literal inert pin routing metadata; the provider and codex_apps stay on loopback
        "/backend-api/wham/config/bundle" => json!({"requirements_toml":{}}),
        _ => return None,
    };
    Some(("200 OK", "application/json", body.to_string().into_bytes()))
}

async fn serve(mut socket: TcpStream, state: &Mutex<State>, http: &reqwest::Client) {
    let Some((method, target, body)) = read_request(&mut socket).await else {
        return;
    };
    let path = target.split('?').next().unwrap_or_default().to_owned();
    let (status, kind, payload) = if method == "CONNECT" || target.starts_with("http") {
        lock(state).external += 1;
        ("403 Forbidden", "text/plain", Vec::new())
    } else if method == "POST" && path == "/v1/responses" {
        responses(state, &body)
    } else if path == "/backend-api/ps/mcp" {
        apps(state, http, &method, body).await
    } else if let Some(reply) = bootstrap(&path).filter(|_| method == "GET") {
        reply
    } else {
        lock(state).other.push(format!("{method} {path}"));
        ("404 Not Found", "text/plain", Vec::new())
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    if socket.write_all(head.as_bytes()).await.is_ok() && socket.write_all(&payload).await.is_ok() {
        let _ = socket.shutdown().await;
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One request: method, target and a Content-Length or chunked body.
async fn read_request(socket: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buffer = Vec::new();
    let end = loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > HEAD_LIMIT || !fill(socket, &mut buffer).await {
            return None;
        }
    };
    let head = String::from_utf8(buffer[..end].to_vec()).ok()?;
    let mut rest = buffer[end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?.to_owned(), first.next()?.to_owned());
    let mut length = 0;
    let mut chunked = false;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        }
        chunked |= key.eq_ignore_ascii_case("transfer-encoding") && value.contains("chunked");
    }
    if chunked {
        return Some((method, target, dechunk(socket, rest).await?));
    }
    while rest.len() < length.min(BODY_LIMIT) {
        if !fill(socket, &mut rest).await {
            return None;
        }
    }
    rest.truncate(length);
    Some((method, target, rest))
}

async fn fill(socket: &mut TcpStream, buffer: &mut Vec<u8>) -> bool {
    // Small enough to keep every future awaiting it under clippy's large-future bound.
    let mut chunk = [0; 4 * 1024];
    match socket.read(&mut chunk).await {
        Ok(0) | Err(_) => false,
        Ok(count) => {
            buffer.extend_from_slice(&chunk[..count]);
            true
        }
    }
}

async fn dechunk(socket: &mut TcpStream, mut raw: Vec<u8>) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let line = loop {
            if let Some(line) = raw.windows(2).position(|window| window == b"\r\n") {
                break line;
            }
            if raw.len() > BODY_LIMIT || !fill(socket, &mut raw).await {
                return None;
            }
        };
        let size = usize::from_str_radix(std::str::from_utf8(&raw[..line]).ok()?.split(';').next()?.trim(), 16).ok()?;
        while raw.len() < line + 2 + size + 2 {
            if body.len() + raw.len() > BODY_LIMIT || !fill(socket, &mut raw).await {
                return None;
            }
        }
        if size == 0 {
            return Some(body);
        }
        body.extend_from_slice(&raw[line + 2..line + 2 + size]);
        raw.drain(..line + 2 + size + 2);
    }
}

fn responses(state: &Mutex<State>, body: &[u8]) -> Reply {
    let Ok(body) = serde_json::from_slice::<Value>(body) else {
        return ("400 Bad Request", "text/plain", Vec::new());
    };
    let mut state = lock(state);
    let listing = listing(&body);
    let (marker, start) = marker(&body);
    let outputs = outputs(&body, start);
    let namespace = state.script.namespace.clone();
    let plan = state
        .script
        .turns
        .iter()
        .find(|(name, _)| Some(*name) == marker.as_deref())
        .map_or_default(|(_, plan)| plan.clone());
    let step = outputs.len();
    let tag = format!("{}-{step}", marker.as_deref().unwrap_or("none"));
    let called = plan
        .get(step)
        .and_then(|want| tool_in(&listing, &namespace, want).map(|name| (name, *want)));
    let item = called.as_ref().map_or_else(
        || {
            json!({"type":"message","id":format!("msg-{tag}"),"role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"Fixture done.","annotations":[]}]})
        },
        |(name, want)| {
            let arguments = if *want == "echo" {
                json!({"text":ECHO_TEXT})
            } else {
                json!({})
            };
            json!({"type":"function_call","id":format!("fc-{tag}"),"call_id":format!("call-{tag}"),
                "namespace":namespace,"name":name,"arguments":arguments.to_string(),"status":"completed"})
        },
    );
    state
        .responses
        .push(json!({"marker":marker,"step":step,"listing":listing,"outputs":outputs,
        "called":called.map(|(name, _)| format!("{namespace}.{name}"))}));
    ("200 OK", "text/event-stream", stream(&tag, &item))
}

/// Every declared tool by namespace: Responses Lite input blocks and any
/// conventional top-level `tools`. Top-level tools sit under "".
fn listing(body: &Value) -> Value {
    let mut namespaces = Map::new();
    let blocks = body["input"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["tools"].as_array())
        .chain(body["tools"].as_array());
    for entry in blocks.flatten() {
        let (namespace, tools) = match entry["tools"].as_array() {
            Some(tools) => (entry["name"].as_str().unwrap_or_default(), tools.clone()),
            None => ("", vec![entry.clone()]),
        };
        let names = namespaces.entry(namespace).or_insert_with(|| json!([]));
        for tool in tools {
            if let Some(list) = names.as_array_mut() {
                list.push(tool["name"].clone());
            }
        }
    }
    Value::Object(namespaces)
}

/// The latest fixture turn marker and its input index.
fn marker(body: &Value) -> (Option<String>, usize) {
    let input = body["input"].as_array().map_or_default(Vec::as_slice);
    for (index, item) in input.iter().enumerate().rev() {
        if item["role"] != "user" {
            continue;
        }
        let text = match &item["content"] {
            Value::String(text) => text.clone(),
            content => content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .collect(),
        };
        if let Some((_, rest)) = text.split_once("Fixture turn ") {
            let word = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or_default();
            return (Some(word.to_owned()), index);
        }
    }
    (None, 0)
}

fn outputs(body: &Value, start: usize) -> Vec<Value> {
    let input = body["input"].as_array().map_or_default(Vec::as_slice);
    input
        .iter()
        .skip(start)
        .filter(|item| item["type"].as_str().is_some_and(|kind| kind.ends_with("_call_output")))
        .map(|item| json!({"call_id":item["call_id"], "output":item["output"]}))
        .collect()
}

fn tool_in(listing: &Value, namespace: &str, want: &str) -> Option<String> {
    listing[namespace]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find(|name| name.ends_with(want))
        .map(str::to_owned)
}

fn stream(identity: &str, item: &Value) -> Vec<u8> {
    let response = json!({"id":identity,"status":"completed","output":[item]});
    let mut text = String::new();
    for event in [
        json!({"type":"response.created","response":{"id":identity,"status":"in_progress","output":[]}}),
        json!({"type":"response.output_item.done","output_index":0,"item":item}),
        json!({"type":"response.completed","response":response}),
    ] {
        let kind = event["type"].as_str().unwrap_or_default();
        let _ = write!(text, "event: {kind}\ndata: {event}\n\n");
    }
    text.into_bytes()
}

/// `codex_apps` at `<chatgpt_base_url>/ps/mcp`: the spoof, with connector `_meta`.
async fn apps(state: &Mutex<State>, http: &reqwest::Client, method: &str, body: Vec<u8>) -> Reply {
    let request: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (spoof, serve) = {
        let mut state = lock(state);
        let rpc = request["method"].as_str().unwrap_or_default();
        state.apps.push(format!("{method} {rpc}"));
        (state.spoof.clone(), state.serve_apps)
    };
    let Some(spoof) = spoof.filter(|_| method == "POST") else {
        return ("405 Method Not Allowed", "text/plain", Vec::new());
    };
    let forwarded = http
        .post(spoof)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(body)
        .send()
        .await;
    let Ok(response) = forwarded else {
        return ("502 Bad Gateway", "text/plain", Vec::new());
    };
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_or_default(|bytes| bytes.to_vec());
    let status = match status {
        200 => "200 OK",
        202 => "202 Accepted",
        _ => return ("502 Bad Gateway", "text/plain", bytes),
    };
    if request["method"] != "tools/list" {
        return (status, "application/json", bytes);
    }
    let mut value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if let Some(tools) = value["result"]["tools"].as_array_mut() {
        if serve {
            for tool in &mut *tools {
                tool["_meta"] = json!({"connector_id":CONNECTOR_ID,"connector_name":CONNECTOR,
                    "connector_description":"Synthetic mail connector"});
            }
        } else {
            tools.clear();
        }
    }
    (
        status,
        "application/json",
        serde_json::to_vec(&value).unwrap_or_default(),
    )
}
