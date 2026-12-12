//! T3 component: production HTTPS and decode on an isolated local TLS origin.
use super::{
    Speaker,
    clip::{ClipError, DURATION, LIMIT, decode},
    intake,
    tools::Audio,
};
use serde_json::json;
use std::sync::Arc;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpListener,
};

const MP3: &[u8] = include_bytes!("clip-tone.mp3");

#[derive(Clone, Copy)]
enum Body {
    Mp3,
    Oversized,
    Downgrade,
}

async fn peer(listener: TcpListener, tls: tokio_rustls::TlsAcceptor, body: Body) -> (bool, usize) {
    let (client, _) = listener.accept().await.unwrap();
    let mut stream = BufReader::new(tls.accept(client).await.unwrap());
    let credentials = request_credentials(&mut stream).await;
    let client = stream.get_mut();
    if matches!(body, Body::Downgrade) {
        let address = listener.local_addr().unwrap();
        let loopback = "http://127.0.0.1";
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: {loopback}:{}/refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            address.port()
        );
        client.write_all(response.as_bytes()).await.unwrap();
        let _ = client.shutdown().await;
        // A refused redirect cannot place a request on the same listener.
        let pending = std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await;
        assert!(pending);
        return (credentials, 0);
    }
    (credentials, stream_body(client, body).await)
}

async fn request_credentials(stream: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> bool {
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    assert_eq!(line, "GET /clip.mp3 HTTP/1.1\r\n");
    let mut credentials = false;
    loop {
        line.clear();
        stream.read_line(&mut line).await.unwrap();
        if line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        credentials |= ["authorization:", "proxy-authorization:", "cookie:", "referer:"]
            .iter()
            .any(|header| lower.starts_with(header));
    }
    credentials
}

async fn stream_body(client: &mut (impl tokio::io::AsyncWrite + Unpin), body: Body) -> usize {
    client
        .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let block = vec![0; 64 * 1024];
    let chunks: Box<dyn Iterator<Item = &[u8]> + Send> = match body {
        Body::Mp3 => Box::new(MP3.chunks(257)),
        Body::Oversized => Box::new(std::iter::repeat_n(
            block.as_slice(),
            (LIMIT + 1024 * 1024) / block.len(),
        )),
        Body::Downgrade => unreachable!(),
    };
    let mut sent = 0;
    for chunk in chunks {
        if client
            .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
            .await
            .is_err()
            || client.write_all(chunk).await.is_err()
            || client.write_all(b"\r\n").await.is_err()
        {
            return sent;
        }
        sent += chunk.len();
    }
    let _ = client.write_all(b"0\r\n\r\n").await;
    sent
}

#[tokio::test]
async fn t3_clip_https_bounded() {
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            rustls::pki_types::PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
        )
        .unwrap();
    let client = intake::https_builder()
        .add_root_certificate(reqwest::Certificate::from_der(cert.der()).unwrap())
        .build()
        .unwrap();
    Speaker::scope(async {
        let speaker = Speaker::current();
        let audio = Audio::new(None, None);
        for body in [Body::Mp3, Body::Oversized, Body::Downgrade] {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let dial = tokio_rustls::TlsAcceptor::from(Arc::new(config.clone()));
            let url = format!("https://{}/clip.mp3", listener.local_addr().unwrap()); // lint-rules: allow-literal loopback
            let server = tokio::spawn(peer(listener, dial, body));
            let outcome = audio.play_with(&json!({"url":url}), || Ok(client.clone())).await;
            let (credentials, sent) = server.await.unwrap();
            assert!(!credentials);
            match body {
                Body::Mp3 => {
                    assert_eq!(sent, MP3.len());
                    assert!(outcome.unwrap()["clip_id"].as_str().unwrap().starts_with("clip-"));
                    assert_eq!(speaker.mixer().clip_count(), 1);
                    let decoded = decode(MP3, DURATION).unwrap();
                    assert_eq!(decoded.pcm.len(), 4800);
                    let crossings = decoded.pcm[480..4320]
                        .windows(2)
                        .filter(|pair| pair[0] <= 0 && pair[1] > 0)
                        .count();
                    assert!((140..=142).contains(&crossings));
                    speaker.stop_all_clips();
                }
                Body::Oversized => {
                    assert_eq!(outcome, Err(ClipError::TooLarge));
                    assert!(sent >= LIMIT);
                }
                Body::Downgrade => assert_eq!(outcome, Err(ClipError::Fetch)),
            }
            assert_eq!(speaker.mixer().clip_count(), 0);
        }
    })
    .await;
}
