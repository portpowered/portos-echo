use axum::body::{Body, to_bytes};
use futures_util::stream;
use hyper::{HeaderMap, Method, Request, Response, StatusCode, Uri, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    net::TcpListener,
    sync::mpsc,
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::TlsAcceptor;

pub(super) struct Observed {
    pub method: Method,
    pub uri: Uri,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(super) enum Reply {
    Complete(StatusCode, Body, Option<String>),
    Disconnect,
    Hold,
}

pub(super) struct Peer {
    pub origin: String,
    pub ca: reqwest::Certificate,
    pub requests: mpsc::UnboundedReceiver<Observed>,
    pub connections: Arc<AtomicUsize>,
    pub released: Arc<tokio::sync::Semaphore>,
    owner: JoinHandle<()>,
}

impl Peer {
    pub async fn start(reply: Reply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut origin = reqwest::Url::parse("https://127.0.0.1").unwrap();
        origin.set_port(Some(listener.local_addr().unwrap().port())).unwrap();
        let origin = origin.origin().ascii_serialization();
        let (tls, ca) = tls();
        let (send, requests) = mpsc::unbounded_channel();
        let connections = Arc::new(AtomicUsize::new(0));
        let released = Arc::new(tokio::sync::Semaphore::new(0));
        let owner = tokio::spawn(serve(listener, tls, send, connections.clone(), released.clone(), reply));
        Self {
            origin,
            ca,
            requests,
            connections,
            released,
            owner,
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.owner.abort();
    }
}

fn tls() -> (TlsAcceptor, reqwest::Certificate) {
    let mut root = CertificateParams::new(Vec::new()).unwrap();
    root.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    root.distinguished_name.push(DnType::CommonName, "Upload fixture CA");
    let ca = rcgen::CertifiedIssuer::self_signed(root, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["127.0.0.1".into()])
        .unwrap()
        .signed_by(&key, &ca)
        .unwrap();
    let server = ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
    (
        TlsAcceptor::from(Arc::new(server)),
        reqwest::Certificate::from_der(ca.der()).unwrap(),
    )
}

async fn serve(
    listener: TcpListener,
    tls: TlsAcceptor,
    observed: mpsc::UnboundedSender<Observed>,
    connections: Arc<AtomicUsize>,
    released: Arc<tokio::sync::Semaphore>,
    reply: Reply,
) {
    let reply = Arc::new(tokio::sync::Mutex::new(Some(reply)));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = tasks.join_next() => {}
            accepted = listener.accept() => {
                let (socket, _) = accepted.unwrap();
                connections.fetch_add(1, Ordering::SeqCst);
                let (tls, observed, reply, released) = (tls.clone(), observed.clone(), reply.clone(), released.clone());
                tasks.spawn(async move {
                    match tls.accept(socket).await {
                        Ok(stream) => {
                            let serve = service_fn(|request| observe(request, observed.clone(), reply.clone()));
                            let _ = http1::Builder::new().keep_alive(false).serve_connection(TokioIo::new(stream), serve).await;
                        }
                        Err(error) => { let _ = writeln!(io::stderr(), "fixture TLS handshake: {error}"); }
                    }
                    released.add_permits(1);
                });
            }
        }
    }
}

async fn observe(
    request: Request<hyper::body::Incoming>,
    observed: mpsc::UnboundedSender<Observed>,
    reply: Arc<tokio::sync::Mutex<Option<Reply>>>,
) -> io::Result<Response<Body>> {
    let (parts, body) = request.into_parts();
    let body = to_bytes(Body::new(body), 128 * 1024).await.unwrap();
    observed
        .send(Observed {
            method: parts.method,
            uri: parts.uri,
            headers: parts.headers,
            body: body.to_vec(),
        })
        .unwrap();
    let reply = reply.lock().await.take();
    match reply {
        Some(Reply::Complete(status, body, location)) => {
            let mut response = Response::builder().status(status);
            if let Some(url) = location {
                response = response.header("location", url);
            }
            Ok(response.body(body).unwrap())
        }
        Some(Reply::Hold) => std::future::pending().await,
        Some(Reply::Disconnect) | None => Err(io::ErrorKind::ConnectionReset.into()),
    }
}

pub(super) fn chunked(parts: Vec<Vec<u8>>) -> Body {
    Body::from_stream(stream::iter(parts.into_iter().map(Ok::<_, io::Error>)))
}
