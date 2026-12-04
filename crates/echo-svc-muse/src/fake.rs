//! A loopback Muse API and VM with generated trust, for T3 tests and simulator
//! journeys. It speaks the link's own wire, binds only 127.0.0.1 and hands out
//! tokens generated here that mean nothing anywhere else.

use std::{io, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use ring::rand::{SecureRandom as _, SystemRandom};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

use crate::clock::{Clock as _, EpochClock};

mod vm;
use vm::serve_vm;

/// The node id in every pairing the fake issues.
pub const NODE_ID: &str = "gadget-fa4e00";
/// The assistant text the fake streams back for every prompt.
pub const PROGRESS: &str = "Working on it";
const VM_ID: &str = "fake-vm";
const HEAD_BYTES: usize = 8192;

/// What the fake saw, in arrival order.
#[derive(Clone, Debug, Default)]
pub struct Observed {
    /// `link.register` requests.
    pub registrations: Vec<Value>,
    /// Prompts sent with `/chat/stream`.
    pub prompts: Vec<Prompt>,
    /// `link.result` replies to reports.
    pub results: Vec<Value>,
    /// Paths of other requests, such as cancellation advisories.
    pub other: Vec<String>,
    /// Lease lookups the API answered.
    pub lookups: usize,
    /// Token refreshes the API answered.
    pub refreshes: usize,
}

/// One prompt the link sent.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub session_id: String,
    /// The task id the prompt names, if any.
    pub task_id: Option<String>,
    pub message: String,
}

/// A running fake. Dropping it stops both listeners.
pub struct FakeMuse {
    api: u16,
    vm: u16,
    pem: Vec<u8>,
    tokens: Tokens,
    observed: watch::Receiver<Observed>,
    commands: mpsc::Sender<Command>,
    workers: [JoinHandle<()>; 2],
}

#[derive(Clone)]
struct Tokens {
    access: String,
    refresh: String,
    vm: String,
}

enum Command {
    Report {
        params: Value,
        reply: oneshot::Sender<Value>,
    },
    Unpair,
}

impl FakeMuse {
    /// Bind the API and VM on loopback with a fresh certificate authority.
    ///
    /// # Errors
    /// Returns an I/O error if a listener, key or certificate is unavailable.
    pub async fn start() -> io::Result<Self> {
        let ca = Ca::new()?;
        let (api_tls, vm_tls) = (ca.server()?, ca.server()?);
        let api = TcpListener::bind("127.0.0.1:0").await?;
        let vm = TcpListener::bind("127.0.0.1:0").await?;
        let tokens = Tokens {
            access: token("access")?,
            refresh: token("refresh")?,
            vm: token("vm")?,
        };
        let (observe, observed) = watch::channel(Observed::default());
        let observe = Arc::new(observe);
        let (commands, receiver) = mpsc::channel(8);
        let (api_port, vm_port) = (api.local_addr()?.port(), vm.local_addr()?.port());
        let workers = [
            tokio::spawn(serve_api(api, api_tls, tokens.clone(), Arc::clone(&observe))),
            tokio::spawn(serve_vm(vm, vm_tls, tokens.vm.clone(), observe, receiver)),
        ];
        Ok(Self {
            api: api_port,
            vm: vm_port,
            pem: ca.pem,
            tokens,
            observed,
            commands,
            workers,
        })
    }

    /// The PEM root that both loopback servers chain to.
    #[must_use]
    pub fn roots_pem(&self) -> &[u8] {
        &self.pem
    }

    /// A pairing in the SDK service's own `pairing.json` format, for import.
    #[must_use]
    pub fn upstream_pairing(&self) -> Vec<u8> {
        #[allow(clippy::cast_precision_loss, reason = "whole seconds fit an f64 exactly")]
        let saved_at = EpochClock.now() as f64;
        json!({
            "node_id": NODE_ID,
            "access_token": self.tokens.access,
            "refresh_token": self.tokens.refresh,
            "access_token_saved_at": saved_at,
            "noise_host": format!("127.0.0.1:{}", self.vm),
            "api_url_v2": format!("https://127.0.0.1:{}", self.api),
            "sdk_token_hint": "fake",
        })
        .to_string()
        .into_bytes()
    }

    /// A snapshot of everything observed so far.
    #[must_use]
    pub fn observed(&self) -> Observed {
        self.observed.borrow().clone()
    }

    /// Wait until the prompt at `index` arrives.
    ///
    /// # Errors
    /// Returns an error if the fake stopped first.
    pub async fn prompt(&self, index: usize) -> io::Result<Prompt> {
        let mut observed = self.observed.clone();
        let seen = observed
            .wait_for(|observed| observed.prompts.len() > index)
            .await
            .map_err(|_| stopped())?;
        seen.prompts.get(index).cloned().ok_or_else(stopped)
    }

    /// Invoke `echo.report.result` on the registered link and return its `link.result`.
    ///
    /// # Errors
    /// Returns an error if no link registered or the link went away first.
    pub async fn report(&self, task_id: &str, status: &str, summary: &str) -> io::Result<Value> {
        let (reply, result) = oneshot::channel();
        let params = json!({"task_id": task_id, "status": status, "summary": summary});
        self.commands
            .send(Command::Report { params, reply })
            .await
            .map_err(|_| stopped())?;
        result.await.map_err(|_| stopped())
    }

    /// Tell the registered link that this gadget was unpaired.
    ///
    /// # Errors
    /// Returns an error if the fake stopped.
    pub async fn unpair(&self) -> io::Result<()> {
        self.commands.send(Command::Unpair).await.map_err(|_| stopped())
    }
}

impl Drop for FakeMuse {
    fn drop(&mut self) {
        for worker in &self.workers {
            worker.abort();
        }
    }
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "fake Muse stopped")
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "fake Muse refused input")
}

fn token(kind: &str) -> io::Result<String> {
    let mut bytes = [0; 16];
    SystemRandom::new().fill(&mut bytes).map_err(|_| invalid())?;
    Ok(format!("fake-{kind}-{}", hex::encode(bytes)))
}

struct Ca {
    pem: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

impl Ca {
    fn new() -> io::Result<Self> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let key = KeyPair::generate().map_err(io::Error::other)?;
        let cert = params.self_signed(&key).map_err(io::Error::other)?;
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            STANDARD.encode(cert.der())
        );
        Ok(Self {
            pem: pem.into_bytes(),
            issuer: Issuer::new(params, key),
        })
    }

    fn server(&self) -> io::Result<TlsAcceptor> {
        let key = KeyPair::generate().map_err(io::Error::other)?;
        let cert = CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .and_then(|params| params.signed_by(&key, &self.issuer))
            .map_err(io::Error::other)?;
        let tls = ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .map_err(io::Error::other)?;
        Ok(TlsAcceptor::from(Arc::new(tls)))
    }
}

async fn serve_api(listener: TcpListener, tls: TlsAcceptor, tokens: Tokens, observe: Arc<watch::Sender<Observed>>) {
    while let Ok((socket, _)) = listener.accept().await {
        let (tls, tokens, observe) = (tls.clone(), tokens.clone(), Arc::clone(&observe));
        tokio::spawn(async move {
            let _ = api_exchange(&tls, socket, &tokens, &observe).await;
        });
    }
}

async fn api_exchange(
    tls: &TlsAcceptor,
    socket: TcpStream,
    tokens: &Tokens,
    observe: &watch::Sender<Observed>,
) -> io::Result<()> {
    let mut socket = BufReader::new(tls.accept(socket).await?);
    let head = read_head(&mut socket).await?;
    let length = header(&head, "content-length").map_or(Ok(0), str::parse::<usize>);
    let mut body = vec![0; length.map_err(|_| invalid())?.min(4096)];
    socket.read_exact(&mut body).await?;
    let authorization = header(&head, "authorization").unwrap_or_default();
    let (status, reply) = if head.starts_with("GET /fetch_vms ") && authorization == format!("Bearer {}", tokens.access)
    {
        observe.send_modify(|observed| observed.lookups += 1);
        let lease =
            json!({"vm_ws_url": "wss://127.0.0.1:1", "vm_auth_token": tokens.vm, "vm_id": VM_ID, "default": true});
        (200, json!({"vm_list": [lease]}))
    } else if head.starts_with("POST /device_token/refresh ")
        && authorization == format!("Bearer hatch_refresh:{}", tokens.refresh)
    {
        observe.send_modify(|observed| observed.refreshes += 1);
        (
            200,
            json!({"access_token": tokens.access, "refresh_token": tokens.refresh}),
        )
    } else {
        (401, json!({"error": "unauthorized"}))
    };
    let reply = reply.to_string();
    let reply = format!(
        "HTTP/1.1 {status} Fake\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
    let socket = socket.get_mut();
    socket.write_all(reply.as_bytes()).await?;
    socket.shutdown().await
}

async fn read_head(socket: &mut BufReader<TlsStream<TcpStream>>) -> io::Result<String> {
    let mut head = String::new();
    loop {
        let previous = head.len();
        if socket.read_line(&mut head).await? == 0 || head.len() > HEAD_BYTES {
            return Err(invalid());
        }
        if &head[previous..] == "\r\n" {
            return Ok(head);
        }
    }
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .filter_map(|line| line.split_once(':'))
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.trim()))
}
