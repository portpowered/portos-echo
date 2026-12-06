//! T3: the paired screen event stream of a prebuilt bridge on loopback.
use super::*;
use tokio::net::TcpStream;

pub(super) async fn stream(address: &str) -> Lines<BufReader<TcpStream>> {
    let mut socket = TcpStream::connect(address).await.unwrap();
    socket
        .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(socket).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
    lines
}

pub(super) async fn state(lines: &mut Lines<BufReader<TcpStream>>) -> Value {
    presentation(lines).await["state"].clone()
}

/// Decode the HTTP body before reading complete screen events. HTTP chunk
/// boundaries need not coincide with SSE record boundaries.
pub(super) struct ScreenEvents {
    response: reqwest::Response,
    pending: Vec<u8>,
}

impl ScreenEvents {
    pub(super) async fn connect(port: u16) -> Self {
        let mut url = reqwest::Url::parse("http://127.0.0.1/events?token=synthetic-screen-pair").unwrap();
        url.set_port(Some(port)).unwrap();
        let response = reqwest::Client::builder()
            .no_proxy()
            .timeout(OBSERVATION_TIMEOUT)
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .expect("connect to paired screen");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.headers()[reqwest::header::CONTENT_TYPE], "text/event-stream");
        Self {
            response,
            pending: Vec::new(),
        }
    }

    pub(super) async fn next(&mut self, phase: &str) -> Result<Option<Value>, String> {
        loop {
            if let Some(end) = self.pending.windows(2).position(|bytes| bytes == b"\n\n") {
                let data = self.pending[..end].strip_prefix(b"data: ").expect("screen event data");
                let frame = serde_json::from_slice(data).expect("screen event JSON");
                self.pending.drain(..end + 2);
                return Ok(Some(frame));
            }
            let Some(chunk) = self
                .response
                .chunk()
                .await
                .map_err(|error| format!("{phase}: HTTP body read failed: {error:?}"))?
            else {
                assert!(self.pending.is_empty(), "{phase}: HTTP body ended inside an SSE record");
                return Ok(None);
            };
            self.pending.extend_from_slice(&chunk);
        }
    }
}

async fn presentation(lines: &mut Lines<BufReader<TcpStream>>) -> Value {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        loop {
            let line = lines.next_line().await.unwrap().unwrap();
            if let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str::<Value>(data).unwrap();
            }
        }
    })
    .await
    .unwrap()
}
