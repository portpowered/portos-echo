//! T3 M5 tool transport: one POST of the arguments to the loopback peer that owns every effect.
//! A compiled relay, since the lab runs it for every adb, bench and bridge call.
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::Path,
    time::Duration,
};

pub fn relay(root: &Path, args: &[String]) -> Result<u8, Box<dyn std::error::Error>> {
    let port: u16 = std::fs::read_to_string(root.join("port"))?.trim().parse()?;
    let body = serde_json::to_vec(args)?;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(
        stream,
        "POST /fixture HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        Ipv4Addr::LOCALHOST,
        body.len()
    )?;
    stream.write_all(&body)?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let end = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("malformed fixture response")?;
    if response[..end].split(|byte| *byte == b' ').nth(1) != Some(b"200".as_slice()) {
        return Ok(1);
    }
    let value: Value = serde_json::from_slice(&response[end + 4..])?;
    match &value["output"] {
        Value::String(text) => io::stdout().write_all(text.as_bytes())?,
        other => write!(io::stdout(), "{other}")?,
    }
    Ok(0)
}
