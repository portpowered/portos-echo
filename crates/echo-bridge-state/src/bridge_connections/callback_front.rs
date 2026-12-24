//! The phone-facing callback front. While a connection sign-in waits, the phone's
//! browser returns to `https://<echo-wifi-ipv4>:8765/callback`; this front ends
//! TLS there and forwards the request line's path and query unchanged to Codex's
//! plain listener on `127.0.0.1:<codex_port>`.
//!
//! Only `GET /callback` and `GET /callback/<segment>` are forwarded; everything
//! else gets 404. A front answers at most [`REQUEST_CAP`] requests, request heads
//! are capped at [`HEAD_BYTES`], and the phone sees one of two fixed pages: no
//! Codex body text is ever copied. Closing the front releases the port.
//!
//! A front can also serve one one-time page (`signin/one_time.rs`), at its own path.
use super::{connect_tls::CertPair, fixed_name::Responder, signin::one_time::Page};
use crate::Error;
use axum::{
    Router,
    extract::{Request, State},
    http::{Method, StatusCode, Uri, header, uri::PathAndQuery},
    response::{IntoResponse as _, Response},
};
use hyper::server::conn::http1;
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    sync::oneshot,
    task::{AbortHandle, JoinHandle, JoinSet},
};
use tokio_rustls::TlsAcceptor;

/// Requests one front answers, forwarded or not.
pub(crate) const REQUEST_CAP: u32 = 8;
/// The largest request head the front reads (hyper's smallest buffer limit).
pub(crate) const HEAD_BYTES: usize = 8192;
const CONNECTIONS: usize = 16;
const CONNECTION_DEADLINE: Duration = Duration::from_secs(30);
const CODEX_DEADLINE: Duration = Duration::from_secs(10);
/// How long a finished front waits for the phone to get its last page.
pub(crate) const LAST_PAGE: Duration = Duration::from_secs(2);
const STATUS_LINE_BYTES: u64 = 256;

const DONE: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" \
    content=\"width=device-width\"><title>Echo</title><p>Signed in. You can go back to your Echo.</p>";
const RETRY: &str = "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" \
    content=\"width=device-width\"><title>Echo</title><p>Sign-in did not finish. Ask your Echo to connect again.</p>";

/// A listening front. Dropping it stops the listener too; [`CallbackFront::close`]
/// also waits until the port is released.
pub(crate) struct CallbackFront {
    stop: oneshot::Sender<Duration>,
    task: JoinHandle<()>,
    counts: Arc<Counts>,
    codex_port: u16,
    name: Option<Responder>,
    #[cfg_attr(not(test), expect(dead_code, reason = "tests reach the front at its bound port"))]
    local: SocketAddr,
}

/// Whether one front still listens, as its own listener task tells it: no
/// port is probed, so no other socket on the host can change the answer.
pub(crate) struct FrontWatch(AbortHandle);

impl FrontWatch {
    /// The listener task still runs, so the socket may still accept.
    pub(crate) fn listening(&self) -> bool {
        !self.0.is_finished()
    }
}

#[derive(Default)]
struct Counts {
    requests: AtomicU32,
    forwarded: AtomicU32,
}

#[derive(Clone)]
struct Front {
    counts: Arc<Counts>,
    codex_port: u16,
    page: Option<Page>,
}

impl CallbackFront {
    /// Listen on `bind` with `cert`, forwarding callbacks to `127.0.0.1:{codex_port}`
    /// and serving `page` when there is one.
    pub(crate) async fn open(
        cert: &CertPair,
        bind: SocketAddr,
        codex_port: u16,
        page: Option<Page>,
    ) -> Result<Self, Error> {
        let tls = acceptor(cert)?;
        let listener = TcpListener::bind(bind).await.map_err(|_| Error::Unavailable)?;
        let local = listener.local_addr().map_err(|_| Error::Unavailable)?;
        let counts = Arc::new(Counts::default());
        let app = Router::new().fallback(handle).with_state(Front {
            counts: Arc::clone(&counts),
            codex_port,
            page,
        });
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(serve(listener, tls, app, stopped));
        Ok(Self {
            stop,
            task,
            counts,
            codex_port,
            name: None,
            local,
        })
    }

    /// Answer the fixed sign-in name for exactly as long as this front is open.
    pub(crate) fn with_name(mut self, name: Option<Responder>) -> Self {
        self.name = name;
        self
    }

    /// Stop listening, drop every open connection and wait for the port to be released.
    pub(crate) async fn close(self) {
        self.stop(Duration::ZERO).await;
    }

    /// Stop listening, let the phone get the page being sent, then close.
    pub(crate) async fn finish(self) {
        self.stop(LAST_PAGE).await;
    }

    pub(crate) async fn stop(self, grace: Duration) {
        let _ = self.stop.send(grace);
        if let Some(name) = self.name {
            name.close().await;
        }
        let _ = self.task.await;
    }

    /// Give Codex's listener a callback the phone brought another way, and say
    /// whether it accepted it.
    pub(crate) async fn pass(&self, target: &str) -> bool {
        self.counts.forwarded.fetch_add(1, Ordering::SeqCst);
        accepted(forward(self.codex_port, target).await)
    }

    /// Watch this front's listener task. It owns the listening socket, so once
    /// the task has finished the socket is closed.
    pub(crate) fn watch(&self) -> FrontWatch {
        FrontWatch(self.task.abort_handle())
    }

    /// Callback requests sent on to Codex so far.
    pub(crate) fn forwarded(&self) -> u32 {
        self.counts.forwarded.load(Ordering::SeqCst)
    }

    /// The address the front listens on.
    #[cfg_attr(not(test), expect(dead_code, reason = "tests reach the front at its bound port"))]
    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.local
    }
}

fn acceptor(cert: &CertPair) -> Result<TlsAcceptor, Error> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.key_der.expose().clone()));
    let mut config = ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::Unavailable)?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert.cert_der.clone())], key)
        .map_err(|_| Error::Unavailable)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn serve(listener: TcpListener, tls: TlsAcceptor, app: Router, mut stopped: oneshot::Receiver<Duration>) {
    let mut connections = JoinSet::new();
    let grace = loop {
        tokio::select! {
            biased;
            grace = &mut stopped => break grace.unwrap_or_default(),
            Some(_) = connections.join_next() => {},
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else { break Duration::ZERO; };
                if connections.len() < CONNECTIONS {
                    connections.spawn(connection(socket, tls.clone(), app.clone()));
                }
            }
        }
    };
    drop(listener);
    if !grace.is_zero() {
        let _ = tokio::time::timeout(grace, async { while connections.join_next().await.is_some() {} }).await;
    }
    connections.shutdown().await;
}

async fn connection(socket: TcpStream, tls: TlsAcceptor, app: Router) {
    let exchange = async move {
        let Ok(stream) = tls.accept(socket).await else {
            return;
        };
        let _ = http1::Builder::new()
            .max_buf_size(HEAD_BYTES)
            .keep_alive(false)
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
            .await;
    };
    let _ = tokio::time::timeout(CONNECTION_DEADLINE, exchange).await;
}

async fn handle(State(front): State<Front>, request: Request) -> Response {
    let (method, uri) = (request.method().clone(), request.uri().clone());
    if let Some(page) = front.page.as_ref().filter(|page| page.owns(uri.path())) {
        return page.answer(request).await;
    }
    if front.counts.requests.fetch_add(1, Ordering::SeqCst) >= REQUEST_CAP {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let Some(target) = callback_target(&method, &uri) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    front.counts.forwarded.fetch_add(1, Ordering::SeqCst);
    if accepted(forward(front.codex_port, target).await) {
        page(StatusCode::OK, DONE)
    } else {
        page(StatusCode::BAD_GATEWAY, RETRY)
    }
}

fn accepted(status: io::Result<u16>) -> bool {
    status.is_ok_and(|status| (200..300).contains(&status))
}

/// The request target to forward: `GET /callback` or `GET /callback/<segment>`,
/// with its query exactly as received.
fn callback_target<'a>(method: &Method, uri: &'a Uri) -> Option<&'a str> {
    if method != Method::GET {
        return None;
    }
    let rest = uri.path().strip_prefix("/callback")?;
    let one_segment = |segment: &str| !segment.is_empty() && !segment.contains('/');
    if !(rest.is_empty() || rest.strip_prefix('/').is_some_and(one_segment)) {
        return None;
    }
    uri.path_and_query().map(PathAndQuery::as_str)
}

/// Send `GET {target}` to Codex's loopback listener and return its status code.
async fn forward(port: u16, target: &str) -> io::Result<u16> {
    let exchange = async {
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        let head = format!(
            "GET {target} HTTP/1.1\r\nHost: {}:{port}\r\nConnection: close\r\n\r\n",
            Ipv4Addr::LOCALHOST
        );
        socket.write_all(head.as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(socket)
            .take(STATUS_LINE_BYTES)
            .read_line(&mut line)
            .await?;
        status_code(&line).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))
    };
    tokio::time::timeout(CODEX_DEADLINE, exchange)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

fn status_code(line: &str) -> Option<u16> {
    let mut parts = line.split(' ');
    parts.next().filter(|version| version.starts_with("HTTP/1."))?;
    parts.next().and_then(|code| code.parse().ok())
}

fn page(status: StatusCode, body: &'static str) -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
    ];
    (status, headers, body).into_response()
}
