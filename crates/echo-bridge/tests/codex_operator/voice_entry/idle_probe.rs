//! T3 through the prebuilt configured bridge with a paused clock and loopback peer.
use super::fixture::embedded_voice::EmbeddedVoice;
use super::*;
use std::{future::Future, task::Poll};
use tokio::net::{TcpListener, TcpStream};

async fn start() -> (EmbeddedVoice, Process, TcpStream) {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let mut process = Process::spawn(fixture.command().arg("--sim-clock"));
    let peer = ready(&fixture.satellite, &mut process).await;
    fixture.assert_owned();
    (fixture, process, peer)
}

async fn ready(listener: &TcpListener, process: &mut Process) -> TcpStream {
    loop {
        let mut peer = listener.accept().await.unwrap().0;
        // The retiring Wyoming supervisor can have a socket queued on the
        // listener. Wait for the connection that finishes startup admission.
        let Some((registration, _)) = bridge_short::frame(&mut peer).await.unwrap() else {
            continue;
        };
        assert_eq!(registration["type"], "run-satellite");
        let Some((describe, _)) = bridge_short::frame(&mut peer).await.unwrap() else {
            continue;
        };
        assert_eq!(describe, probe_request());
        info(&mut peer).await;
        let mut byte = [0];
        tokio::select! {
            line = process.line() => {
                assert_eq!(line, r#"{"event":"bridge.ready"}"#);
                return peer;
            }
            closed = peer.peek(&mut byte) => assert_eq!(closed.unwrap(), 0),
        }
    }
}

async fn assert_describe(peer: &mut TcpStream) {
    assert_eq!(bridge_short::read(peer).await, (probe_request(), Vec::<u8>::new()));
}

fn probe_request() -> Value {
    json!({"type":"describe","data":null,"data_length":0,"payload_length":0})
}

async fn info(peer: &mut (impl tokio::io::AsyncWrite + Unpin)) {
    bridge_short::send(peer, "info", json!({"satellite":{"name":"synthetic"}})).await;
}

pub(super) async fn advance(process: &mut Process, milliseconds: u64) {
    let receipt = process
        .command(&json!({"action":"advance_clock","milliseconds":milliseconds}).to_string())
        .await;
    assert_eq!(
        serde_json::from_str::<Value>(&receipt).unwrap(),
        json!({"event":"bridge.clock_advanced","milliseconds":milliseconds})
    );
}

async fn clock_until<F: Future>(process: &mut Process, phase: &str, event: F) -> F::Output {
    tokio::pin!(event);
    let mut steps = 0..250;
    loop {
        assert!(steps.next().is_some(), "no progress during {phase}");
        if let Poll::Ready(result) = std::future::poll_fn(|cx| Poll::Ready(event.as_mut().poll(cx))).await {
            return result;
        }
        advance(process, 25).await;
    }
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_trace_idle_volume() {
    tokio::time::timeout(RUN_LIVENESS, idle_volume()).await.unwrap();
}

async fn idle_volume() {
    const IDLE_MS: u64 = 600_000;
    const STEP_MS: u64 = 50;
    let (fixture, mut process, mut peer) = start().await;
    let serviced = service_idle_probes(&mut process, &mut peer, IDLE_MS / STEP_MS, STEP_MS).await;
    // The satellite stays connected until the bridge has exited. The last
    // step can leave a describe unanswered; closing the satellite first fails
    // that probe and races the stop, which then exits 1 with "wyoming".
    process.finish(0).await;
    drop(peer);
    fixture.assert_released();
    let events = trace(&fixture.root().join("trace"));
    let mut counts = std::collections::BTreeMap::new();
    for row in &events {
        *counts.entry(row["event"].as_str().unwrap()).or_insert(0) += 1;
    }
    // Each subsequent describe is causally after completion of the previous
    // one. Clock steps round the timer and can include loopback dispatch time.
    let probes_completed = serviced.saturating_sub(1);
    writeln!(
        std::io::stdout(),
        "idle_ms={IDLE_MS} trace_lines={} probes_completed={probes_completed} events={counts:?}",
        events.len()
    )
    .unwrap();
    assert!((500..=599).contains(&probes_completed));
    assert!(events.len() < 50);
    for event in ["wyoming.probe_ok", "bridge.recovering", "run.started"] {
        assert_eq!(counts.get(event), None, "unexpected idle event {event}");
    }
}

async fn service_idle_probes(process: &mut Process, peer: &mut TcpStream, steps: u64, step_ms: u64) -> usize {
    let (reader, mut writer) = peer.split();
    let mut lines = BufReader::new(reader).lines();
    let mut serviced = 0;
    for _ in 0..steps {
        if idle_probe_step(process, &mut lines, &mut writer, step_ms).await {
            serviced += 1;
            // Give the bridge's loopback and presentation tasks a drain
            // before further ticks charge time to the next probe.
            let receipt = process
                .command(r#"{"action":"advance_playout","milliseconds":0}"#)
                .await;
            let receipt: Value = serde_json::from_str(&receipt).unwrap();
            assert_eq!(receipt["event"], "bridge.clock_advanced");
            assert_eq!(receipt["milliseconds"], 0);
        }
    }
    serviced
}

async fn idle_probe_step(
    process: &mut Process,
    lines: &mut Lines<BufReader<tokio::net::tcp::ReadHalf<'_>>>,
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    step_ms: u64,
) -> bool {
    let step = advance(process, step_ms);
    tokio::pin!(step);
    tokio::select! {
        biased;
        line = lines.next_line() => {
            assert_eq!(serde_json::from_str::<Value>(&line.unwrap().unwrap()).unwrap(), probe_request());
            info(writer).await;
            step.await;
            true
        },
        () = &mut step => false,
    }
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn idle_probe_configured_timeout_reports_once_per_outage() {
    tokio::time::timeout(RUN_LIVENESS, configured_outages()).await.unwrap();
}

async fn configured_outages() {
    let (fixture, mut process, mut peer) = start().await;
    let path = fixture.root().join("trace");
    let startup = &rows(&path, "bridge.started")[0];
    let address = startup["health_addr"].as_str().unwrap();
    for (attempt, delay, failures, recoveries) in [(1, 1000, 1, 0), (2, 2000, 1, 0), (3, 4000, 2, 1)] {
        timeout_probe(&mut process, &mut peer, address).await;
        if attempt != 2 {
            assert_probe_failure(&path, attempt, delay, failures).await;
        }
        assert_counts(&path, failures, recoveries);
        peer = restart_peer(&mut process, &fixture.satellite, &path, attempt, delay).await;
        if attempt >= 2 {
            assert_probe_recovery(&mut process, &mut peer, &path, recoveries + 1).await;
        }
    }
    clock_until(
        &mut process,
        "pending probe before shutdown",
        assert_describe(&mut peer),
    )
    .await;
    process.finish(0).await;
    fixture.assert_released();
    assert_counts(&path, 2, 2);
    assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
    writeln!(
        std::io::stdout(),
        "configured timeout outages=2 failure=2 recovery=2 pending_shutdown_edges=0 exit=0"
    )
    .unwrap();
}

async fn timeout_probe(process: &mut Process, peer: &mut TcpStream, address: &str) {
    clock_until(process, "idle describe before timeout", assert_describe(peer)).await;
    advance(process, 5001).await;
    // A retry drops the connection holding the unanswered describe.
    assert_eq!(
        clock_until(process, "expired peer closes", peer.read(&mut [0]))
            .await
            .unwrap(),
        0
    );
    clock_until(process, "retry reports unhealthy", recovering(address)).await;
}

async fn assert_probe_failure(path: &Path, attempt: u64, delay: u64, failures: usize) {
    let row = wait_rows(path, "bridge.recovering", failures).await;
    assert_eq!(row["attempt"], attempt);
    assert_eq!(row["reason"], "deadline");
    assert_eq!(row["delay_ms"], delay);
}

async fn restart_peer(
    process: &mut Process,
    listener: &TcpListener,
    path: &Path,
    attempt: u64,
    delay: u64,
) -> TcpStream {
    advance(process, delay + 1).await;
    // The retry delay is simulated. Leave the replacement generation's
    // startup timeout untouched while it authenticates.
    let replacement = tokio::time::timeout(STAGE_LIVENESS, ready(listener, process)).await;
    assert!(
        replacement.is_ok(),
        "retry {attempt} did not reach ready: {:?}",
        trace(path)
    );
    replacement.unwrap()
}

async fn assert_probe_recovery(process: &mut Process, peer: &mut TcpStream, path: &Path, recoveries: usize) {
    clock_until(process, "first probe after outage", assert_describe(peer)).await;
    info(peer).await;
    let row = wait_rows(path, "wyoming.probe_ok", recoveries).await;
    assert_eq!(row["run_id"], "connection-1");
    assert_eq!(row["provider_auth_mode"], "chatgpt");
    assert_eq!(row.as_object().unwrap().len(), 4);
}

async fn recovering(address: &str) {
    while !health(address, "GET", "/healthz").await.contains(r#""live":"error""#) {
        tokio::task::yield_now().await;
    }
}

async fn wait_rows(path: &Path, event: &str, count: usize) -> Value {
    loop {
        if let Some(row) = rows(path, event).into_iter().nth(count - 1) {
            return row;
        }
        tokio::task::yield_now().await;
    }
}

fn rows(path: &Path, event: &str) -> Vec<Value> {
    let bytes = std::fs::read(path).unwrap();
    bytes
        .split_inclusive(|&byte| byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .map(|line| serde_json::from_slice::<Value>(line).unwrap())
        .filter(|row| row["event"] == event)
        .collect()
}

fn assert_counts(path: &Path, failures: usize, recoveries: usize) {
    assert_eq!(rows(path, "bridge.recovering").len(), failures);
    assert_eq!(rows(path, "wyoming.probe_ok").len(), recoveries);
    assert_eq!(rows(path, "run.started").len(), 0);
}
