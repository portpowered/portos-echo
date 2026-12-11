//! A paired page stream and the same media GET the browser makes.
use serde_json::Value;
use std::net::SocketAddr;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::TcpStream,
};

const PAIRING: &str = "synthetic-local-screen";

pub(super) struct Page {
    address: SocketAddr,
    lines: Lines<BufReader<TcpStream>>,
}

impl Page {
    pub(super) async fn connect(trace: &[Value]) -> Result<Self, String> {
        let address: SocketAddr = trace
            .iter()
            .find(|row| row["event"] == "screen.listening")
            .and_then(|row| row["address"].as_str())
            .ok_or("photo edit: no screen listener")?
            .parse()
            .map_err(|_| "photo edit: invalid screen address")?;
        if address.ip() != std::net::Ipv4Addr::LOCALHOST || address.port() == 0 {
            return Err("photo edit: expected a loopback screen".into());
        }
        let mut socket = TcpStream::connect(address)
            .await
            .map_err(|_| "photo edit: screen connection failed")?;
        socket
            .write_all(format!("GET /events?token={PAIRING}&a2ui=1 HTTP/1.0\r\nHost: local\r\n\r\n").as_bytes())
            .await
            .map_err(|_| "photo edit: screen registration failed")?;
        let mut lines = BufReader::new(socket).lines();
        if !matches!(line(&mut lines).await?.as_str(), "HTTP/1.0 200 OK" | "HTTP/1.1 200 OK") {
            return Err("photo edit: screen refused pairing".into());
        }
        Ok(Self { address, lines })
    }

    pub(super) async fn image(&mut self, expected: &str) -> Result<(), String> {
        while line(&mut self.lines).await? != "event: a2ui" {}
        for _ in 0..2 {
            let data = line(&mut self.lines).await?;
            let data = data.strip_prefix("data: ").ok_or("photo edit: invalid page event")?;
            let message: Value = serde_json::from_str(data).map_err(|_| "photo edit: invalid A2UI data")?;
            if let Some(components) = message["updateComponents"]["components"].as_array()
                && components
                    .iter()
                    .any(|item| item["component"] == "Image" && item["url"] == expected)
            {
                return Ok(());
            }
            while line(&mut self.lines).await? != "event: a2ui" {}
        }
        Err("photo edit: expected published image on the page".into())
    }

    pub(super) async fn read_png(&self, path: &str, expected: &[u8]) -> Result<(usize, u16), String> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|_| "photo edit: screen client failed")?;
        let url = format!("http://{}{path}", self.address); // lint-rules: allow-literal validated loopback listener
        let paired = client
            .get(&url)
            .query(&[("token", PAIRING)])
            .send()
            .await
            .map_err(|_| "photo edit: paired image request failed")?;
        if paired.status() != 200
            || paired
                .headers()
                .get("content-type")
                .is_none_or(|mime| mime != "image/png")
        {
            return Err("photo edit: expected 200 image/png".into());
        }
        let bytes = paired.bytes().await.map_err(|_| "photo edit: PNG body unavailable")?;
        if bytes.as_ref() != expected {
            return Err("photo edit: PNG bytes differ".into());
        }
        let public = client
            .get(&url)
            .send()
            .await
            .map_err(|_| "photo edit: unpaired image request failed")?;
        let status = public.status().as_u16();
        if status != 401
            || public
                .bytes()
                .await
                .map_err(|_| "photo edit: unpaired response body unavailable")?
                .starts_with(b"\x89PNG")
        {
            return Err("photo edit: unpaired image was not refused".into());
        }
        Ok((bytes.len(), status))
    }
}

async fn line(lines: &mut Lines<BufReader<TcpStream>>) -> Result<String, String> {
    lines
        .next_line()
        .await
        .map_err(|_| "photo edit: page stream failed")?
        .ok_or_else(|| "photo edit: page stream closed".into())
}
