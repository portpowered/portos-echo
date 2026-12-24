//! Fixtures for the call tests, here and in echo-bridge: a call's signaling over in-memory
//! JSONL with a fake app server, controlled media peers and a tool host. They return
//! `Result` and never panic; an exchange other than the expected one is an `Err`.
mod peers;
mod tools;

pub use peers::{Controlled, Received, State, Voice, channel, peer, voice};
pub use tools::{Host, HostState, budget, catalog, catalog_with_local, done, tool, turn};

use super::{MediaCall, Options};
use crate::bridge_trace::Trace;
use echo_codex::codex_io::RpcIo;
use echo_media::MediaPeer;
use serde_json::{Value, json};
use std::{fmt::Debug, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf},
    time::Instant,
};

/// The call's end of the in-memory JSONL pipe.
pub type Io = RpcIo<ReadHalf<DuplexStream>, WriteHalf<DuplexStream>>;
/// The fake app server's end of the pipe.
pub type Server = BufReader<DuplexStream>;
/// A fixture's result; the error says what differed from the expected exchange.
pub type Checked<T> = Result<T, String>;

/// A call IO and the fake app server at its other end.
///
/// # Errors
/// The JSON-RPC IO refused its default limits.
pub fn fixture() -> Checked<(Io, Server)> {
    let (client, server) = tokio::io::duplex(65_536);
    let (reader, writer) = tokio::io::split(client);
    let io =
        RpcIo::new(reader, writer, echo_codex::codex_rpc::Limits::default()).map_err(|error| format!("{error:?}"))?;
    Ok((io, BufReader::new(server)))
}

/// The call options the fake app server expects: `Live prompt` over `Client audio bridge`.
#[must_use]
pub fn options() -> Options<'static> {
    Options {
        instructions: "Client audio bridge",
        prompt: "Live prompt",
        model: Some("fixture-model"),
        effort: None,
        speed: echo_config::DelegateSpeed::Standard,
        time_zone: None,
        wake_time: echo_bridge_core::bridge_time::now,
        web_search: echo_config::WebSearch::default(),
        exec_cwd: None,
        connections: None,
    }
}

/// Five seconds from now on the (paused) clock.
#[must_use]
pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

/// The next JSON line the call wrote.
///
/// # Errors
/// The pipe failed or closed, or the line was not JSON.
pub async fn read(server: &mut Server) -> Checked<Value> {
    let mut line = String::new();
    if server.read_line(&mut line).await.map_err(|error| error.to_string())? == 0 {
        return Err("the call closed its end of the pipe".into());
    }
    serde_json::from_str(&line).map_err(|error| error.to_string())
}

/// Write `value` to the call as one JSON line.
///
/// # Errors
/// The pipe failed.
pub async fn write(server: &mut Server, value: Value) -> Checked<()> {
    let mut bytes = serde_json::to_vec(&value).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    server
        .get_mut()
        .write_all(&bytes)
        .await
        .map_err(|error| error.to_string())
}

/// Send the call a `method` notification with `params`.
///
/// # Errors
/// The pipe failed.
pub async fn notification(server: &mut Server, method: &str, params: Value) -> Checked<()> {
    write(server, json!({"method":method,"params":params})).await
}

/// Answer the call's `thread/start` with `thread-1`; the request's params.
///
/// # Errors
/// The next request was not a `thread/start` without `jsonrpc`, or the pipe failed.
pub async fn thread(server: &mut Server) -> Checked<Value> {
    let request = read(server).await?;
    same(&request["method"], &json!("thread/start"))?;
    same(&request.get("jsonrpc"), &None)?;
    write(
        server,
        json!({"id":request["id"],"result":{"thread":{"id":"thread-1"}}}),
    )
    .await?;
    Ok(request["params"].clone())
}

/// Answer the thread and the realtime start of [`options`]; the thread's params.
///
/// # Errors
/// As [`start_with_prompt`].
pub async fn start(server: &mut Server) -> Checked<Value> {
    start_with_prompt(server, "Live prompt").await
}

/// Answer the thread and a realtime start with `prompt`, sending the SDP answer first;
/// the thread's params.
///
/// # Errors
/// The requests differed from a thread start and the exact realtime start, or the pipe failed.
pub async fn start_with_prompt(server: &mut Server, prompt: &str) -> Checked<Value> {
    let params = thread(server).await?;
    let request = read(server).await?;
    same(&request["method"], &json!("thread/realtime/start"))?;
    same(
        &request["params"],
        &json!({
            "threadId":"thread-1","outputModality":"audio","transport":{"type":"webrtc","sdp":"fixture-offer"},
            "version":"v3","includeStartupContext":false,"clientManagedHandoffs":false,
            "prompt":prompt,
            "initialItems":[{"role":"developer","text":prompt}]
        }),
    )?;
    // Real app servers can emit SDP before the request's reply.
    notification(
        server,
        "thread/realtime/sdp",
        json!({"threadId":"foreign","sdp":"wrong"}),
    )
    .await?;
    notification(
        server,
        "thread/realtime/sdp",
        json!({"threadId":"thread-1","sdp":"fixture-answer"}),
    )
    .await?;
    write(server, json!({"id":request["id"],"result":{}})).await?;
    Ok(params)
}

/// Answer the call's realtime stop, closing the thread's realtime first.
///
/// # Errors
/// The next request was not the stop of `thread-1`, or the pipe failed.
pub async fn stop(server: &mut Server) -> Checked<()> {
    let request = read(server).await?;
    same(&request["method"], &json!("thread/realtime/stop"))?;
    same(&request["params"], &json!({"threadId":"thread-1"}))?;
    notification(server, "thread/realtime/closed", json!({"threadId":"foreign"})).await?;
    // The matching close may precede the acknowledgement, too.
    notification(server, "thread/realtime/closed", json!({"threadId":"thread-1"})).await?;
    write(server, json!({"id":request["id"],"result":{}})).await
}

fn same<T: PartialEq + Debug + ?Sized>(found: &T, expected: &T) -> Checked<()> {
    if found == expected {
        Ok(())
    } else {
        Err(format!("found {found:?}, expected {expected:?}"))
    }
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin, P: MediaPeer> MediaCall<'_, R, W, P> {
    /// Trace the call's setup stages to `trace`, without the media setup observer.
    pub fn set_setup_trace(&mut self, trace: Trace) {
        self.call.setup_trace = Some(trace);
    }
}
