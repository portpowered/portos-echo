use super::*;
use std::net::{Ipv4Addr, SocketAddr};

#[cfg(target_os = "linux")]
#[path = "fixture/embedded_voice.rs"]
pub(super) mod embedded_voice;

/// The trace is append-only across runtime generations and process images.
/// Count only complete `screen.listening` records in the caller's trace.
pub(super) async fn screen_address(path: &Path, generation: usize) -> SocketAddr {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        let mut polls = tokio::time::interval(POLL_INTERVAL);
        loop {
            polls.tick().await;
            if let Some(address) = traced_screen(path, generation) {
                break address;
            }
        }
    })
    .await
    .map_err(|_| format!("missing screen.listening for generation {generation} in {path:?}"))
    .unwrap()
}

fn traced_screen(path: &Path, generation: usize) -> Option<SocketAddr> {
    let bytes = std::fs::read(path)
        .map(Some)
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(error),
        })
        .expect("read bridge screen trace")?;
    let end = bytes.iter().rposition(|&byte| byte == b'\n')?;
    let row = bytes[..end]
        .split(|&byte| byte == b'\n')
        .map(|line| serde_json::from_slice::<Value>(line).unwrap())
        .filter(|row| row["event"] == "screen.listening")
        .nth(generation)?;
    let address: SocketAddr = row["address"].as_str().unwrap().parse().unwrap();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(address.port(), 0);
    Some(address)
}

/// Standalone sign-in publishes a prompt without a runtime trace. Resolve
/// only IPv4 listeners whose socket inodes are held by that bridge child.
#[cfg(target_os = "linux")]
pub(super) async fn signin_screen(process: &mut Process) -> SocketAddr {
    let pid = process.child.id().expect("sign-in child PID after prompt");
    let proc = PathBuf::from(format!("/proc/{pid}"));
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        let mut polls = tokio::time::interval(POLL_INTERVAL);
        loop {
            polls.tick().await;
            let addresses = child_listeners(&proc);
            let status = process.child.try_wait().unwrap();
            assert!(status.is_none(), "sign-in bridge exited after prompt: {status:?}");
            let addresses = addresses.map_err(|error| format!("reading sign-in bridge {pid} listeners: {error}"))?;
            match addresses.as_slice() {
                [] => (),
                [address] => break Ok(*address),
                addresses => {
                    break Err(format!(
                        "sign-in bridge {pid} has ambiguous loopback listeners: {addresses:?}"
                    ));
                }
            }
        }
    })
    .await
    .map_err(|_| format!("sign-in bridge {pid} did not expose an IPv4 loopback listener after its prompt"))
    .unwrap()
    .unwrap()
}

#[cfg(target_os = "linux")]
fn child_listeners(proc: &Path) -> std::io::Result<Vec<SocketAddr>> {
    let mut sockets = std::collections::HashSet::new();
    for fd in std::fs::read_dir(proc.join("fd"))? {
        let target = match std::fs::read_link(fd?.path()) {
            Ok(target) => target,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if let Some(inode) = target.to_str().and_then(|link| link.strip_prefix("socket:[")) {
            sockets.insert(inode.strip_suffix(']').unwrap().to_owned());
        }
    }
    let tcp = std::fs::read_to_string(proc.join("net/tcp"))?;
    Ok(tcp
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields[3] != "0A" || !sockets.contains(fields[9]) {
                return None;
            }
            let (ip, port) = fields[1].split_once(':').unwrap();
            let ip = Ipv4Addr::from(u32::from_str_radix(ip, 16).unwrap().to_ne_bytes());
            let port = u16::from_str_radix(port, 16).unwrap();
            (ip == Ipv4Addr::LOCALHOST && port != 0).then_some((ip, port).into())
        })
        .collect())
}

/// The bridge's `run-satellite` registration data. The pinned hassmic reads
/// it only from the frame's data segment, never inline in the header.
#[cfg(target_os = "linux")]
pub(super) async fn registration(satellite: &mut tokio::net::TcpStream) -> Value {
    let mut decoder = echo_contracts::wyoming::Decoder::new();
    loop {
        let byte = tokio::io::AsyncReadExt::read_u8(satellite).await.unwrap();
        if let Some(event) = decoder.feed(&[byte]).unwrap().pop() {
            assert_eq!(event.header.r#type, "run-satellite");
            assert_eq!(event.header.data, None);
            return event.data.unwrap();
        }
    }
}
