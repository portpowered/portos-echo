//! T3: Wyoming frame helpers for a test peer of the prebuilt bridge.
use super::*;
use echo_contracts::wyoming::{Event, Header, encode};
pub(super) async fn send(stream: &mut (impl tokio::io::AsyncWrite + Unpin), kind: &str, data: Value) {
    stream
        .write_all(&encode(&Event {
            header: Header {
                r#type: kind.into(),
                data: Some(data),
                data_length: 0,
                payload_length: 0,
            },
            data: None,
            payload: vec![],
        }))
        .await
        .unwrap();
}
pub(super) async fn read(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> (Value, Vec<u8>) {
    let (header, bytes) = frame(stream).await.unwrap().unwrap();
    let length = usize::try_from(header["payload_length"].as_u64().unwrap_or(0)).unwrap();
    (header, bytes[bytes.len() - length..].to_vec())
}
pub(super) async fn frame(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
) -> std::io::Result<Option<(Value, Vec<u8>)>> {
    let mut bytes = Vec::new();
    loop {
        let mut byte = [0];
        if stream.read(&mut byte).await? == 0 {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof))
            };
        }
        bytes.push(byte[0]);
        if bytes.len() > 8192 {
            return Err(std::io::Error::other("satellite header too large"));
        }
        if byte[0] == b'\n' {
            break;
        }
    }
    let header: Value = serde_json::from_slice(&bytes)?;
    let body = ["data_length", "payload_length"]
        .iter()
        .map(|key| usize::try_from(header[key].as_u64().unwrap_or(0)).unwrap())
        .sum::<usize>();
    let start = bytes.len();
    bytes.resize(start + body, 0);
    stream.read_exact(&mut bytes[start..]).await?;
    Ok(Some((header, bytes)))
}
pub(super) async fn read_reply(
    stream: &mut (impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin),
) -> (Value, Vec<u8>) {
    loop {
        let event = read(stream).await;
        if event.0["type"] != "describe" {
            return event;
        }
        // An idle probe can already be on the wire when the wake arrives.
        // Answer that control request without hiding any unexpected audio.
        assert_eq!(event.1, Vec::<u8>::new());
        send(stream, "info", json!({"satellite":{"name":"synthetic"}})).await;
    }
}
