//! T3. A private, one-test CA and HTTPS server pinned to loopback exercise the
//! real relay. The same resolver tests reject loopback in production.
use super::*;
use axum::body::to_bytes;
use std::{net::SocketAddr, process::Stdio};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};

const PEER: &str = r"
import http.server, ssl
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args): pass
    def do_GET(self):
        if any(name in self.headers for name in ['Cookie', 'Authorization', 'Referer']) or 'token=' in self.path:
            self.send_error(403)
            return
        if self.path in ('/redirect', '/refuse'):
            self.send_response(302)
            self.send_header('Location', '/radio/master.m3u8' if self.path == '/redirect' else 'https://127.0.0.1/private')
            self.end_headers()
            return
        code, mime = 200, 'application/vnd.apple.mpegurl'
        if self.path == '/radio/master.m3u8':
            data = b'#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000\nlive.m3u8?sig=synthetic\n'
        elif self.path == '/radio/live.m3u8?sig=synthetic':
            data = b'#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\nclip.ts\n'
        elif self.path == '/radio/clip.ts':
            data, mime = b'\x47segment', 'video/mp2t'
        elif self.path == '/media.mp3' and self.headers.get('Range') == 'bytes=3-6':
            data, code, mime = b'abcd', 206, 'audio/mpeg'
        else:
            self.send_error(404)
            return
        self.send_response(code)
        self.send_header('Content-Type', mime)
        self.send_header('Set-Cookie', 'ignored=true')
        self.send_header('Content-Length', str(len(data)))
        if code == 206:
            self.send_header('Content-Range', 'bytes 3-6/100')
            self.send_header('Accept-Ranges', 'bytes')
        self.end_headers()
        self.wfile.write(data)

peer = http.server.HTTPServer(('127.0.0.1',0), Handler)
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
ctx.load_cert_chain('peer.pem', 'key.pem')
peer.socket = ctx.wrap_socket(peer.socket, server_side=True)
print(peer.server_port, flush=True)
peer.serve_forever()
";

struct Peer {
    client: Client,
    port: u16,
    process: Child,
}

impl Peer {
    async fn start() -> Self {
        let root = tempfile::tempdir().unwrap();
        let valid = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=audio.example.com",
                "-addext",
                "subjectAltName=DNS:audio.example.com",
                "-addext",
                "basicConstraints=critical,CA:FALSE",
                "-keyout",
                "key.pem",
                "-out",
                "peer.pem",
            ])
            .current_dir(root.path())
            .output()
            .await
            .unwrap();
        assert!(valid.status.success());
        let mut process = Command::new("python3")
            .args(["-B", "-u", "-c", PEER])
            .current_dir(root.path())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut line)
            .await
            .unwrap();
        let port = line.trim().parse().unwrap();
        let peer: SocketAddr = ([127, 0, 0, 1], port).into();
        let client = crate::packs::download::trusted_builder(&root.path().join("peer.pem"))
            .await
            .unwrap()
            .resolve("audio.example.com", peer)
            .build()
            .unwrap();
        Self { client, port, process }
    }

    fn source(&self, asset: &str) -> Arc<Source> {
        let url = uri::parse(&format!("https://audio.example.com:{}/{asset}", self.port)).unwrap();
        let source = Arc::new(Source::new(url));
        source.client.set(self.client.clone()).unwrap();
        source
    }
}

#[tokio::test]
async fn t3_relay_rewrites_master_and_live_children_and_preserves_one_byte_range() {
    let mut peer = Peer::start().await;
    let query = "token=synthetic";
    let source = peer.source("redirect");
    let index = serve(source.clone(), "0.mp3", query, None).await.unwrap();
    assert_eq!(index.headers()[header::CONTENT_TYPE], "application/vnd.apple.mpegurl");
    let body = to_bytes(index.into_body(), 1024).await.unwrap();
    assert_eq!(
        body,
        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=64000\n1.m3u8?token=synthetic\n"
    );
    let live = serve(source.clone(), "1.m3u8", query, None).await.unwrap();
    let body = to_bytes(live.into_body(), 1024).await.unwrap();
    assert_eq!(
        body,
        "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\n2.ts?token=synthetic\n"
    );
    let segment = serve(source.clone(), "2.ts", query, None).await.unwrap();
    assert_eq!(segment.headers()[header::CONTENT_TYPE], "video/mp2t");
    assert_eq!(to_bytes(segment.into_body(), 1024).await.unwrap(), &b"\x47segment"[..]);
    source.cancel();
    assert_eq!(serve(source, "2.ts", query, None).await.unwrap_err(), StatusCode::GONE);
    let track = peer.source("media.mp3");
    let seek = serve(track.clone(), "0.mp3", query, Some("bytes=3-6")).await.unwrap();
    assert_eq!(seek.status(), 206);
    assert_eq!(seek.headers()[header::CONTENT_RANGE], "bytes 3-6/100");
    assert_eq!(seek.headers()[header::ACCEPT_RANGES], "bytes");
    assert_eq!(seek.headers()[header::CONTENT_LENGTH], "4");
    assert!(!seek.headers().contains_key(header::SET_COOKIE));
    assert_eq!(to_bytes(seek.into_body(), 128).await.unwrap(), "abcd");
    assert_eq!(
        serve(peer.source("refuse"), "0.mp3", query, None).await.unwrap_err(),
        INVALID
    );
    peer.process.kill().await.unwrap();
}
