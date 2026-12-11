use super::{
    helper_dir::{self, HelperDir},
    status_cache::StatusCache,
    wire::{self, Error, RESULT_LIMIT, Reading, Request},
};
use echo_device::wifi::{self, Join, Status};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Stdio},
    sync::{Mutex, Once},
    time::Duration,
};

static SWEEP: Once = Once::new();
static STATUS: Mutex<StatusCache> = Mutex::new(StatusCache::EMPTY);

/// Run one request; the caller holds the radio lock, so the cache is uncontended.
pub(super) fn operate(socket: &Path, request: Request) -> Result<Vec<u8>, Error> {
    let mut cache = STATUS.lock().map_err(|_| Error::Unavailable)?;
    match request {
        Request::Status => (),
        Request::Scan => return exchange(socket, request),
        Request::Join { .. } | Request::Forget { .. } => {
            cache.clear();
            return exchange(socket, request);
        }
    }
    if let Some(reply) = cache.get((super::HANDLER.monotonic)()) {
        return Ok(reply);
    }
    let reply = exchange(socket, request)?;
    cache.store((super::HANDLER.monotonic)(), reply.clone());
    Ok(reply)
}

fn exchange(socket: &Path, request: Request) -> Result<Vec<u8>, Error> {
    let op = request.operation();
    let mut radio = Radio::start(socket, matches!(request, Request::Join { .. })).map_err(|_| Error::Unavailable)?;
    if let Request::Join { ssid, password } = request {
        let outcome = wifi::join(&mut radio, &ssid, password.expose());
        return Ok(wire::join_result(outcome));
    }
    let data = request.data();
    if let Request::Forget { .. } = request {
        let reply: Value = radio.call(&data).ok_or(Error::Unavailable)?;
        if reply == json!("not-saved") {
            return Err(Error::NotSaved);
        }
        return serde_json::from_value::<Reading>(reply)
            .map(|status| wire::success(op, status.project()))
            .map_err(|_| Error::Unavailable);
    }
    radio
        .call::<Reading>(&data)
        .map(|reading| wire::success(op, reading.project()))
        .ok_or(Error::Unavailable)
}

struct Radio {
    pipe: BufReader<UnixStream>,
    _dex: HelperDir,
}

impl Radio {
    fn start(socket: &Path, join: bool) -> io::Result<Self> {
        let parent = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
        SWEEP.call_once(|| {
            // Earlier bridge processes may have left helper dirs; removing
            // thousands of them must not delay this first request.
            let parent = parent.to_owned();
            let _ = std::thread::Builder::new()
                .name("wifi-sweep".into())
                .spawn(move || helper_dir::sweep(&parent, std::process::id()));
        });
        let dex = HelperDir::create(parent, echo_device::WIFI_DEX)?;
        let (local, child) = UnixStream::pair()?;
        local.set_read_timeout(Some(Duration::from_secs(if join { 62 } else { 9 })))?;
        local.set_write_timeout(Some(Duration::from_secs(1)))?;
        // The native satellite ignores SIGCHLD and the kernel reaps its children.
        // The helper watchdog closes this private pipe if a framework call hangs.
        Command::new("/system/bin/app_process")
            .env("CLASSPATH", dex.dex())
            .args(["/", "EchoWifi"])
            .args(join.then_some(OsStr::new("join")))
            .stdin(Stdio::from(OwnedFd::from(child.try_clone()?)))
            .stdout(Stdio::from(OwnedFd::from(child)))
            .stderr(Stdio::null())
            .spawn()?;
        Ok(Self {
            pipe: BufReader::new(local),
            _dex: dex,
        })
    }

    fn call<T: DeserializeOwned>(&mut self, message: &Value) -> Option<T> {
        writeln!(self.pipe.get_mut(), "{message}").ok()?;
        let mut reply = Vec::new();
        (&mut self.pipe).take(RESULT_LIMIT).read_until(b'\n', &mut reply).ok()?;
        if reply.pop() != Some(b'\n') {
            return None;
        }
        serde_json::from_slice(&reply).ok()
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        let _ = self.pipe.get_ref().shutdown(Shutdown::Both);
    }
}

impl Join for Radio {
    fn prepare(&mut self, ssid: &str, password: &str) -> bool {
        self.call(&json!({"op":"prepare","ssid":ssid,"password":password}))
            .unwrap_or(false)
    }

    fn associate(&mut self) -> Option<Status> {
        self.call::<Reading>(&json!({"op":"associate"})).and_then(as_status)
    }

    fn restore(&mut self) -> Option<Status> {
        self.call::<Reading>(&json!({"op":"restore"})).and_then(as_status)
    }

    fn status(&mut self) -> Option<Status> {
        self.call::<Reading>(&json!({"op":"status"})).and_then(as_status)
    }
}

fn as_status(reading: Reading) -> Option<Status> {
    match reading.project() {
        Reading::Status { ssid, reachable } => Some(Status { ssid, reachable }),
        Reading::Scan { .. } => None,
    }
}
