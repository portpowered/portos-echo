//! Full-stack stdin driver: the far end of one Live WebRTC call, on loopback.
//!
//! The A2UI end-to-end test (`make e2e-a2ui`) fakes the Live provider and
//! hands this process the bridge's SDP offer. It answers, keeps the media
//! connection alive and, when told, speaks a short synthetic reply, so the real
//! bridge plays real decoded audio to its satellite. Input lines:
//! `{"offer": "<sdp>"}` and `{"speak": <frames>}`. Output lines:
//! `{"answer": "<sdp>"}`, `{"event": "remote.ready"}` and, once a reply's
//! frames are on the wire, `{"event": "remote.spoke"}`.
use echo_live::{AudioFrame, LivePeer};
use serde_json::{Value, json};
use std::{error::Error, io::Write};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::Instant,
};

type Result<T = ()> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn emit(value: &Value) -> Result {
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

/// One media step: flush, then receive or run the next timer.
async fn step(peer: &mut LivePeer) -> Result {
    while peer.pop_audio().is_some() {}
    let deadline = peer.flush().await?;
    tokio::select! {
        result = peer.readable() => {
            result?;
            peer.receive(Instant::now().into_std()).await?;
        }
        () = tokio::time::sleep_until(deadline.into()) => peer.timeout(Instant::now().into_std()).await?,
    }
    Ok(())
}

/// A quiet 20 ms tone per frame, enough for the bridge to decode and play.
async fn speak(peer: &mut LivePeer, encoder: &mut echo_audio::OpusEncoder, sequence: &mut u16, frames: u64) -> Result {
    let mut bytes = [0; 1275];
    for _ in 0..frames {
        let size = encoder.encode(&[3000; 960], &mut bytes)?;
        let payload = bytes.get(..size).ok_or("encoder overflow")?.to_vec();
        peer.send_audio(
            AudioFrame {
                sequence: *sequence,
                timestamp: u32::from(*sequence).wrapping_mul(960),
                payload,
            },
            Instant::now().into_std(),
        )
        .await?;
        *sequence = sequence.wrapping_add(1);
    }
    peer.flush().await?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result {
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let first: Value = serde_json::from_str(&input.next_line().await?.ok_or("no offer")?)?;
    let offer = first["offer"].as_str().ok_or("first line must carry the offer")?;
    let mut peer = LivePeer::bind(([127, 0, 0, 1], 0).into(), Instant::now().into_std()).await?;
    let answer = peer.answer(offer).await?;
    emit(&json!({"answer": answer}))?;
    let mut encoder = echo_audio::OpusEncoder::new()?;
    let mut sequence = 0_u16;
    let mut ready = false;
    loop {
        if !ready && peer.ready() {
            ready = true;
            emit(&json!({"event": "remote.ready"}))?;
        }
        tokio::select! {
            line = input.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let command: Value = serde_json::from_str(&line)?;
                let frames = command["speak"].as_u64().ok_or("unknown command")?;
                if !peer.ready() {
                    return Err("speak before media readiness".into());
                }
                speak(&mut peer, &mut encoder, &mut sequence, frames).await?;
                emit(&json!({"event": "remote.spoke"}))?;
            }
            result = step(&mut peer) => result?,
        }
    }
}
