use serde_json::Value;
use std::{net::SocketAddr, path::Path};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::TcpStream,
};

pub(super) fn trace(path: &Path) -> Vec<Value> {
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("read tool fixture trace: {error}"),
    };
    contents
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

pub(super) async fn screen_address(path: &Path, generation: usize) -> SocketAddr {
    loop {
        if let Some(row) = trace(path)
            .into_iter()
            .filter(|row| row["event"] == "screen.listening")
            .nth(generation)
        {
            let address: SocketAddr = row["address"].as_str().unwrap().parse().unwrap();
            assert!(address.ip().is_loopback());
            return address;
        }
        tokio::task::yield_now().await;
    }
}

pub(super) type Screen = Lines<BufReader<TcpStream>>;

pub(super) async fn screen_stream(address: SocketAddr) -> Screen {
    let mut socket = TcpStream::connect(address).await.unwrap();
    socket
        .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(socket).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
    lines
}

pub(super) async fn ready(address: SocketAddr) -> Screen {
    let mut lines = screen_stream(address).await;
    loop {
        let state = screen_state(&mut lines).await;
        if state["state"] == "ready" && state["message"] == "Echo Live ready" {
            return lines;
        }
    }
}

pub(super) async fn screen_state(lines: &mut Screen) -> Value {
    loop {
        let line = lines.next_line().await.unwrap().expect("paired screen remained open");
        if let Some(data) = line.strip_prefix("data: ") {
            return serde_json::from_str::<Value>(data).unwrap()["state"].clone();
        }
    }
}
