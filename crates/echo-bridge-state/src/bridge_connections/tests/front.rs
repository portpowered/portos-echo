//! T3: the callback front on loopback, with ephemeral ports and a fake Codex
//! listener that records each request line it gets.
use super::super::{
    callback_front::{CallbackFront, HEAD_BYTES, REQUEST_CAP},
    connect_tls::{CertPair, load_or_create_cert},
};
use std::net::{Ipv4Addr, SocketAddr};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpSocket},
    sync::mpsc,
};

const CODEX_BODY: &str = "codex-internal-detail";
const DONE: &str = "You can go back to your Echo.";
const RETRY: &str = "Sign-in did not finish";

/// A fake Codex listener answering every request with `status`. Each request
/// line arrives on the receiver before its answer is written.
pub(super) async fn fake_codex(status: u16) -> (u16, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (seen, lines) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut reader = BufReader::new(socket);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).await.unwrap() <= 2 {
                    break;
                }
            }
            seen.send(line.trim_end().to_owned()).unwrap();
            let reply = format!(
                "HTTP/1.1 {status} Fake\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CODEX_BODY}",
                CODEX_BODY.len()
            );
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
    });
    (port, lines)
}

struct Fixture {
    front: CallbackFront,
    codex: mpsc::UnboundedReceiver<String>,
    cert: CertPair,
    _private: tempfile::TempDir,
}

async fn fixture(codex_status: u16) -> Fixture {
    let private = tempfile::tempdir().unwrap();
    let cert = load_or_create_cert(private.path()).unwrap();
    let (codex_port, codex) = fake_codex(codex_status).await;
    let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let front = CallbackFront::open(&cert, bind, codex_port, None).await.unwrap();
    Fixture {
        front,
        codex,
        cert,
        _private: private,
    }
}

fn client() -> reqwest::Client {
    // The front's certificate is self-signed for the phone to accept; the test
    // pins it by comparing the served DER instead.
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .tls_info(true)
        .no_proxy()
        .build()
        .unwrap()
}

fn url(front: &CallbackFront, target: &str) -> String {
    format!("https://{}{target}", front.local_addr()) // lint-rules: allow-literal the loopback callback front
}

/// Status and body of one request.
async fn get(front: &CallbackFront, target: &str) -> (u16, String) {
    let response = client().get(url(front, target)).send().await.unwrap();
    (response.status().as_u16(), response.text().await.unwrap())
}

#[tokio::test]
async fn front_forwards_callback_path_and_query_unchanged() {
    let mut fixture = fixture(200).await;
    let targets = [
        "/callback?code=c&state=s&iss=https%3A%2F%2Fas.test",
        "/callback/abc123?code=c&state=s",
    ];
    for target in targets {
        let response = client().get(url(&fixture.front, target)).send().await.unwrap();
        let served = response
            .extensions()
            .get::<reqwest::tls::TlsInfo>()
            .and_then(reqwest::tls::TlsInfo::peer_certificate)
            .unwrap()
            .to_vec();
        assert_eq!(served, fixture.cert.cert_der);
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response.headers()["content-type"].to_str().unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(response.headers()["referrer-policy"].to_str().unwrap(), "no-referrer");
        let body = response.text().await.unwrap();
        assert!(body.contains(DONE), "{body}");
        assert!(!body.contains(CODEX_BODY));
        assert_eq!(fixture.codex.recv().await.unwrap(), format!("GET {target} HTTP/1.1"));
    }
    assert_eq!(fixture.front.forwarded(), 2);
    fixture.front.close().await;
}

#[tokio::test]
async fn front_maps_codex_failure_to_retry_page() {
    let mut fixture = fixture(400).await;
    let (status, body) = get(&fixture.front, "/callback?error=access_denied&state=s").await;
    assert_eq!(status, 502);
    assert!(body.contains(RETRY), "{body}");
    assert!(!body.contains(CODEX_BODY));
    assert!(!body.contains(DONE));
    assert_eq!(
        fixture.codex.recv().await.unwrap(),
        "GET /callback?error=access_denied&state=s HTTP/1.1"
    );
    assert_eq!(fixture.front.forwarded(), 1);
    fixture.front.close().await;
}

#[tokio::test]
async fn front_retry_page_when_codex_is_not_listening() {
    let private = tempfile::tempdir().unwrap();
    let cert = load_or_create_cert(private.path()).unwrap();
    // Bound and never listening: connections are refused, and no other
    // socket can take the port while the test holds it.
    let closed = TcpSocket::new_v4().unwrap();
    closed.bind((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    let bind = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let front = CallbackFront::open(&cert, bind, closed_port, None).await.unwrap();
    let (status, body) = get(&front, "/callback?code=c&state=s").await;
    assert_eq!(status, 502);
    assert!(body.contains(RETRY), "{body}");
    front.close().await;
}

#[tokio::test]
async fn front_refuses_other_paths_and_methods() {
    let mut fixture = fixture(200).await;
    for target in ["/", "/favicon.ico", "/callbackx", "/callback/a/b", "/callback/"] {
        assert_eq!(get(&fixture.front, target).await.0, 404, "{target}");
    }
    let posted = client()
        .post(url(&fixture.front, "/callback?code=c&state=s"))
        .send()
        .await
        .unwrap();
    assert_eq!(posted.status().as_u16(), 404);
    assert_eq!(fixture.front.forwarded(), 0);
    fixture.front.close().await;
    assert!(fixture.codex.try_recv().is_err());
}

#[tokio::test]
async fn front_caps_requests_and_head_size() {
    let mut fixture = fixture(200).await;
    let padding = "a".repeat(HEAD_BYTES + 1);
    let oversized = client()
        .get(url(&fixture.front, "/callback?code=c&state=s"))
        .header("x-padding", padding)
        .send()
        .await;
    // hyper answers 431; a reset that races the answer is a refusal too.
    assert!(matches!(
        oversized.map(|response| response.status().as_u16()),
        Err(_) | Ok(431)
    ));
    assert_eq!(fixture.front.forwarded(), 0);
    for round in 0..REQUEST_CAP {
        let target = format!("/callback?code=c{round}&state=s");
        assert_eq!(get(&fixture.front, &target).await.0, 200);
        assert_eq!(fixture.codex.recv().await.unwrap(), format!("GET {target} HTTP/1.1"));
    }
    let (status, body) = get(&fixture.front, "/callback?code=late&state=s").await;
    assert_eq!(status, 429);
    assert!(!body.contains(DONE));
    assert_eq!(fixture.front.forwarded(), REQUEST_CAP);
    fixture.front.close().await;
    assert!(fixture.codex.try_recv().is_err());
}

#[tokio::test]
async fn front_close_releases_port() {
    let fixture = fixture(200).await;
    let front = fixture.front.watch();
    assert_eq!(get(&fixture.front, "/").await.0, 404);
    assert!(front.listening());
    fixture.front.close().await;
    // The listener task owns the listening socket: once it has ended, the
    // port is released. Close returns only after that.
    assert!(!front.listening());
}
