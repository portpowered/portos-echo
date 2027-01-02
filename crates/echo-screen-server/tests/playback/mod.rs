//! T3 paired loopback screen. The test display reads only events and posts
//! observations. It never asks for the public source.
use crate::support::{Result, TOKEN, connect, head, request, server};
use echo_contracts::endpoint::media::{Command, Playback, SourceType, State};
use echo_screen_server::playback::Player;
use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    net::TcpStream,
    task::JoinHandle,
};

type Pending = JoinHandle<std::result::Result<Playback, &'static str>>;

fn play() -> Command {
    Command::PlayUri {
        uri: "https://audio.example.com/news.m3u8?sig=synthetic".into(), // lint-rules: allow-literal mock player on loopback only
        title: Some("Live news".into()),
        source_type: SourceType::LiveStream,
        offset_in_milliseconds: 0,
    }
}

async fn next(stream: &mut BufReader<TcpStream>, player: Player, command: Command) -> Result<(Pending, Value)> {
    let pending = tokio::spawn(async move { player.command(command).await });
    let mut line = String::new();
    let mut named = false;
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 {
            return Err("event stream closed".into());
        }
        if line.trim() == "event: playback" {
            named = true;
        }
        if let Some(data) = line.strip_prefix("data: ") {
            assert!(named);
            assert!(!data.contains("sig="));
            assert!(!data.contains("audio.example.com"));
            return Ok((pending, serde_json::from_str(data.trim())?));
        }
    }
}

async fn screen(addr: SocketAddr) -> Result<BufReader<TcpStream>> {
    let mut stream = connect(addr, "GET", &format!("/events?token={TOKEN}&playback=1"), "", "").await?;
    assert!(head(&mut stream).await?.starts_with("HTTP/1.1 200"));
    Ok(stream)
}

async fn send(addr: SocketAddr, event: &Value, sequence: u64, state: State, ms: u64, expected: u16) -> Result {
    let path = format!("/_screen/playback?token={TOKEN}");
    let body = json!({"id":event["id"],"sequence":sequence,"state":state,"positionMs":ms});
    let headers = format!("Origin: http://{addr}\r\nContent-Type: application/json\r\n"); // lint-rules: allow-literal mock player on loopback only
    assert_eq!(
        request(addr, "POST", &path, &body.to_string(), &headers).await?,
        (expected, String::new())
    );
    Ok(())
}

#[tokio::test]
async fn t3_playback_orders_receipts_controls_progress_and_end() -> Result {
    let (mut server, _tx) = server().await?;
    let addr = server.bound_addr;
    let player = server.player();
    let updates = player.subscribe();
    let mut stream = screen(addr).await?;
    let (start, event) = next(&mut stream, player.clone(), play()).await?;
    let resource = event["command"]["uri"].as_str().ok_or("missing local handle")?;
    assert!(resource.starts_with("/_screen/playback/") && resource.ends_with("/0.m3u8"));
    assert_eq!(request(addr, "GET", resource, "", "").await?.0, 401);
    let path = format!("{resource}?token={TOKEN}");
    assert_eq!(
        request(addr, "GET", &path, "", "Origin: https://other.invalid\r\n") // lint-rules: allow-literal mock player on loopback only
            .await?
            .0,
        403
    );
    assert_eq!(
        request(addr, "GET", &path, "", "Range: bytes=1-4,7-9\r\n").await?.0,
        416
    );
    send(addr, &event, 1, State::Playing, 0, 409).await?;
    send(addr, &event, 1, State::Playing, 275, 204).await?;
    assert_eq!(start.await??.state, State::Playing);
    send(addr, &event, 1, State::Playing, 1400, 409).await?;
    send(addr, &event, 2, State::Playing, 1275, 204).await?;
    assert_eq!(updates.borrow().position_ms, Some(1275));
    let (pause, paused) = next(&mut stream, player.clone(), Command::Pause).await?;
    send(addr, &event, 3, State::Playing, 2250, 409).await?;
    send(addr, &paused, 1, State::Paused, 1330, 204).await?;
    assert_eq!(pause.await??.state, State::Paused);
    let (resume, playing) = next(&mut stream, player.clone(), Command::Play).await?;
    send(addr, &playing, 1, State::Playing, 1770, 204).await?;
    assert_eq!(resume.await??.title.as_deref(), Some("Live news"));
    let (stop, stopped) = next(&mut stream, player, Command::Stop).await?;
    send(addr, &stopped, 1, State::Stopped, 1770, 204).await?;
    assert_eq!(stop.await??, Playback::default());
    assert_eq!(*updates.borrow(), Playback::default());
    assert_eq!(request(addr, "GET", &path, "", "").await?.0, 404);
    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn t3_playback_rejects_unpaired_or_malformed_reports_and_revocation_cancels_pending() -> Result {
    let (mut server, _tx) = server().await?;
    let addr = server.bound_addr;
    let mut stream = screen(addr).await?;
    let player = server.player();
    let (pending, event) = next(&mut stream, player.clone(), play()).await?;
    let path = format!("/_screen/playback?token={TOKEN}");
    let json = "Content-Type: application/json\r\n";
    let origin = format!("Origin: http://{addr}\r\n"); // lint-rules: allow-literal mock player on loopback only
    let ok = format!("{origin}{json}");
    let body = json!({"id":event["id"],"sequence":1,"state":"PLAYING","positionMs":200}).to_string();
    for (uri, data, headers, code) in [
        ("/_screen/playback", body.as_str(), ok.as_str(), 401),
        (&format!("{path}&token={TOKEN}"), &body, &ok, 401),
        (&path, &body, json, 403),
        (&path, &body, &format!("{ok}{origin}"), 403),
        (
            &path,
            &body,
            &format!("Origin: https://elsewhere.invalid\r\n{json}"), // lint-rules: allow-literal mock player on loopback only
            403,
        ),
        (&path, &body, &origin, 415),
        (&path, "{}", &ok, 400),
        (&path, &body.replace("PLAYING", "other"), &ok, 400),
        (&path, &body.replace("200", "-1"), &ok, 400),
        (&path, &" ".repeat(513), &ok, 413),
    ] {
        assert_eq!(request(addr, "POST", uri, data, headers).await?, (code, String::new()));
    }
    assert_eq!(player.subscribe().borrow().state, State::Loading);
    server.revoke_pairing().await?;
    assert_eq!(pending.await?, Err("NOT_READY"));
    assert_eq!(*player.subscribe().borrow(), Playback::default());
    send(addr, &event, 1, State::Playing, 200, 401).await?;
    assert_eq!(player.command(play()).await, Err("NOT_READY"));
    server.shutdown().await?;
    Ok(())
}
