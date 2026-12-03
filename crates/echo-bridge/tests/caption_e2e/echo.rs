//! The loopback Echo: hassmic under `-D`, recording when each event arrived.
use super::*;

/// One event the device was sent: its type, the loudest sample of its audio
/// and when it arrived.
#[derive(Clone)]
pub(super) struct Sent {
    pub(super) kind: String,
    pub(super) level: u16,
    pub(super) at: Instant,
}

pub(super) type Wire = Arc<Mutex<Vec<Sent>>>;

/// Wakes once registered, answers probes, and reports `played` for a
/// finished reply and for a flush.
pub(super) async fn device(listener: tokio::net::TcpListener, wire: Wire) {
    let mut stream = listener.accept().await.unwrap().0;
    loop {
        let (header, payload) = bridge_short::read(&mut stream).await;
        let at = Instant::now();
        let kind = header["type"].as_str().unwrap().to_owned();
        match kind.as_str() {
            "describe" => {
                bridge_short::send(&mut stream, "info", json!({"satellite":{"name":"synthetic"}})).await;
                continue;
            }
            "run-satellite" => {
                let row: Value = serde_json::from_str(
                    include_str!("../../../../tests/fixtures/wyoming/wake-word.jsonl")
                        .lines()
                        .nth(1)
                        .unwrap(),
                )
                .unwrap();
                bridge_short::send(&mut stream, "run-pipeline", row["header"]["data"].clone()).await;
            }
            "audio-stop" | "hassmic-flush" => bridge_short::send(&mut stream, "played", json!({})).await,
            _ => (),
        }
        let (samples, _) = payload.as_chunks::<2>();
        let level = samples.iter().map(|s| i16::from_le_bytes(*s).unsigned_abs()).max();
        let end = kind == "hassmic-end";
        wire.lock().unwrap().push(Sent {
            kind,
            level: level.unwrap_or(0),
            at,
        });
        if end {
            return;
        }
    }
}

/// When the first reply chunk at least as loud as `level` arrived.
pub(super) fn first_at(wire: &Wire, level: u16) -> Instant {
    let wire = wire.lock().unwrap();
    let chunk = wire
        .iter()
        .find(|sent| sent.kind == "audio-chunk" && sent.level >= level);
    chunk.expect("the device received the reply audio").at
}

/// When the last audible reply chunk arrived.
pub(super) fn last_audible_at(wire: &Wire) -> Instant {
    let wire = wire.lock().unwrap();
    let chunk = wire.iter().rfind(|sent| sent.kind == "audio-chunk" && sent.level > 0);
    chunk.expect("the device received the reply audio").at
}

/// When the device first received an event of `kind`.
pub(super) fn arrived(wire: &Wire, kind: &str) -> Option<Instant> {
    wire.lock()
        .unwrap()
        .iter()
        .find(|sent| sent.kind == kind)
        .map(|sent| sent.at)
}
