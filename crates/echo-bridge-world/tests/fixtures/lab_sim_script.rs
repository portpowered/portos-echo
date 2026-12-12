//! Controlled T3 bridge at the runner's public child-process boundary.
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;

use echo_bridge_world::bridge_world::witness::HelperWorld;
use echo_wyoming::WyomingClient;
use serde_json::{Value, json};

fn env(name: &str) -> Result<String, Box<dyn std::error::Error>> {
    Ok(std::env::var(name)?)
}

async fn endpoints() -> Result<(HelperWorld, WyomingClient), Box<dyn std::error::Error>> {
    let address: SocketAddr = env("ECHO_LAB_WYOMING_ADDR")?.parse()?;
    if address.ip() != Ipv4Addr::LOCALHOST {
        return Err("invalid target".into());
    }
    let world = HelperWorld::new(address)?;
    let client = world.connect().await?;
    client.run_satellite().await?;
    client.describe().await?;
    let mut addresses = vec![address];
    for name in ["ECHO_LAB_MCP_URL", "ECHO_LAB_LIVE_URL"] {
        let url = env(name)?;
        let addr: SocketAddr = url
            .strip_prefix("http://")
            .ok_or("invalid URL")?
            .split('/')
            .next()
            .ok_or("missing address")?
            .parse()?;
        if addr.ip() != Ipv4Addr::LOCALHOST {
            return Err("invalid target".into());
        }
        let stream = tokio::net::TcpStream::connect(addr).await?;
        addresses.push(stream.peer_addr()?);
    }
    std::fs::write(env("ECHO_LAB_SIM_ENDPOINTS")?, serde_json::to_vec(&addresses)?)?;
    Ok((world, client))
}

fn trace(path: &PathBuf, records: &Value, append: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .append(append)
        .create_new(!append)
        .open(path)?;
    for record in records.as_array().ok_or("expected records")? {
        // Deliberately fragment each JSON line; the consumer must handle writes.
        let text = format!("{record}\n");
        let (a, b) = text.as_bytes().split_at(text.len() / 2);
        file.write_all(a)?;
        file.flush()?;
        file.write_all(b)?;
        file.flush()?;
    }
    Ok(())
}

// Test coordinator holds all three real owners live until both worlds have
// announced their endpoints. No endpoint is compared after it can be reused.
async fn ready_barrier(script: &Value) -> Result<(), Box<dyn std::error::Error>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    if let Some(address) = script["ready_barrier"].as_str() {
        let address: SocketAddr = address.parse()?;
        if address.ip() != Ipv4Addr::LOCALHOST {
            return Err("invalid coordinator target".into());
        }
        let mut control = tokio::net::TcpStream::connect(address).await?;
        let mut endpoints = std::fs::read(env("ECHO_LAB_SIM_ENDPOINTS")?)?;
        endpoints.push(b'\n');
        control.write_all(&endpoints).await?;
        if control.read_u8().await? != b'G' {
            return Err("invalid coordinator release".into());
        }
    }
    Ok(())
}

async fn run() -> Result<u8, Box<dyn std::error::Error>> {
    let script: Value = serde_json::from_slice(&std::fs::read(env("ECHO_LAB_SIM_SCRIPT")?)?)?;
    let (world, client) = endpoints().await?;
    let path = PathBuf::from(env("ECHO_LAB_TRACE_PATH")?);
    if script["missing_trace"] != true {
        trace(&path, &script["records"], false)?;
    }
    if let Some(ui) = script.get("ui") {
        std::fs::write(env("ECHO_LAB_UI_STATE_PATH")?, serde_json::to_vec(ui)?)?;
    }
    if script["block_report"] == true {
        std::fs::create_dir(path.parent().ok_or("missing parent")?.join("report.pending"))?;
    }
    ready_barrier(&script).await?;
    if script["no_ready"] != true {
        writeln!(io::stdout(), "{}", json!({"event":"bridge.ready"}))?;
    }
    if script["completed"] == true {
        writeln!(
            io::stdout(),
            "{}",
            json!({"event":"bridge.run_completed","run_id":"one"})
        )?;
    }
    io::stdout().flush()?;
    if let Some(code) = script["exit_code"].as_u64() {
        client.close().await?;
        world.publish()?;
        return Ok(u8::try_from(code)?);
    }
    if script["cancel"] == true {
        std::fs::write(env("ECHO_LAB_SIM_CANCEL")?, b"cancel")?;
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let result = io::stdin().read(&mut [0]);
        let _ = send.send(result);
    });
    receive.await??;
    if let Some(records) = script.get("late") {
        trace(&path, records, true)?;
    }
    if let Some(raw) = script["raw_tail"].as_str() {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)?
            .write_all(raw.as_bytes())?;
    }
    client.close().await?;
    world.publish()?;
    if script["fail_close"] == true {
        return Err("controlled close failure".into());
    }
    Ok(0)
}

// A private copy beside the prebuilt CLI forwards to the selected real binary.
// Inherited standard pipes preserve the runner's EOF/readiness protocol.
fn collected_child() -> Option<std::process::ExitCode> {
    let executable = std::env::current_exe().ok()?;
    let selection = executable.with_extension("target");
    if !selection.is_file() {
        return None;
    }
    Some(collect_selected(&executable, &selection).unwrap_or(std::process::ExitCode::FAILURE))
}

fn collect_selected(executable: &std::path::Path, selection: &std::path::Path) -> io::Result<std::process::ExitCode> {
    let root = executable
        .parent()
        .ok_or_else(|| io::Error::other("missing adapter directory"))?;
    let receipt = receipt(root)?;
    let target = std::fs::read_to_string(selection)?;
    let mut command = std::process::Command::new(target);
    command.args(std::env::args_os().skip(1));
    // The runner discards a bridge's stderr and never publishes it. This test copy keeps what would
    // be discarded beside its receipt, so a failing sim_host test can print the tail.
    if stderr_discarded() {
        command.stderr(std::fs::File::create(receipt.with_extension("stderr"))?);
    }
    let status = command.status()?;
    std::fs::write(
        receipt.with_extension("collected"),
        json!({"owner_completed":true,"status":status.code()}).to_string(),
    )?;
    Ok(std::process::ExitCode::from(
        u8::try_from(status.code().unwrap_or(1)).unwrap_or(1),
    ))
}

// Only a discarded stderr is redirected; one the runner reads (its exit diagnostic) stays inherited.
#[cfg(unix)]
fn stderr_discarded() -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata("/proc/self/fd/2"), std::fs::metadata("/dev/null")) {
        (Ok(own), Ok(null)) => own.dev() == null.dev() && own.ino() == null.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn stderr_discarded() -> bool {
    false
}

fn receipt(root: &std::path::Path) -> io::Result<PathBuf> {
    for generation in 0_u64.. {
        let path = root.join(format!("{}-{generation}", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.with_extension("started"))
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("owner receipt generations exhausted"))
}

// The CLI's --python boundary also carries multiline -c helpers. Forward
// those as argv, without a command shell interpreting their contents.
fn python_adapter() -> Option<std::process::ExitCode> {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if !arguments.first().is_some_and(|arg| arg == "-c" || arg == "-u") {
        return None;
    }
    let mut command = std::process::Command::new("python3");
    if arguments[0] == "-u" {
        command
            .arg("-u")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../echo-lab/src/lab_run/sim/host_tests/owner.py"
            ))
            .arg(std::env::var_os("ECHO_LAB_TEST_HOST_DIRECTORY")?);
    }
    let status = command.args(arguments).status().ok()?;
    Some(std::process::ExitCode::from(
        u8::try_from(status.code().unwrap_or(1)).unwrap_or(1),
    ))
}

fn main() -> std::process::ExitCode {
    if let Some(status) = collected_child().or_else(python_adapter) {
        return status;
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| -> Box<dyn std::error::Error> { Box::new(e) })
        .and_then(|r| r.block_on(run()));
    std::process::ExitCode::from(result.unwrap_or(1))
}
