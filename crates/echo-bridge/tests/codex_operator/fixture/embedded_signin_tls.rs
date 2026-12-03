//! Terminate TLS in front of the same loopback issuer used by the sign-in tests.
use super::*;
use std::fmt::Write as _;
use std::process::Stdio;

const RELAY: &str = r"
import select
import socket
import socketserver
import ssl
import sys
from threading import Thread

context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain('ca.pem', 'key.pem')
backend = ('127.0.0.1', int(sys.argv[1]))

class Relay(socketserver.BaseRequestHandler):
    def handle(self):
        try:
            with context.wrap_socket(self.request, server_side=True) as client:
                with socket.create_connection(backend) as issuer:
                    while True:
                        readable = [client] if client.pending() else select.select([client, issuer], [], [])[0]
                        for source in readable:
                            block = source.recv(8192)
                            if not block:
                                return
                            (issuer if source is client else client).sendall(block)
        except OSError:
            pass

with socketserver.ThreadingTCPServer(('127.0.0.1', 0), Relay) as server:
    server.daemon_threads = True
    Thread(target=server.serve_forever, daemon=True).start()
    print(server.server_address[1], flush=True)
    sys.stdin.read()
    server.shutdown()
";

pub(super) struct Peer {
    pub origin: String,
    pub certificate: PathBuf,
    process: tokio::process::Child,
}

impl Peer {
    pub(super) async fn start(root: &Path, backend: u16) -> Self {
        let certificate = certificate(root).await;
        let mut process = Command::new("python3")
            .args(["-u", "-c", RELAY, &backend.to_string()])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut readiness = BufReader::new(process.stdout.take().unwrap());
        let mut port = String::new();
        tokio::time::timeout(ISSUER_TIMEOUT, readiness.read_line(&mut port))
            .await
            .unwrap()
            .unwrap();
        let port: u16 = port.trim().parse().unwrap();
        let prefix = "https://127.0.0.1";
        Self {
            origin: format!("{prefix}:{port}"),
            certificate,
            process,
        }
    }

    pub(super) async fn close(mut self) {
        drop(self.process.stdin.take());
        assert!(
            tokio::time::timeout(ISSUER_TIMEOUT, self.process.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
    }
}

pub(super) async fn certificate(root: &Path) -> PathBuf {
    let output = Command::new("openssl")
        .current_dir(root)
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
            "/CN=synthetic",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-out",
            "ca.pem",
            "-keyout",
            "key.pem",
        ])
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    root.join("ca.pem")
}

pub(super) fn configure_ca(root: &Path, certificate: &Path) -> String {
    let path = root.join("bridge.toml");
    let mut config = std::fs::read_to_string(&path).unwrap();
    writeln!(config, "ca_file = '{}'", certificate.display()).unwrap();
    std::fs::write(path, &config).unwrap();
    config
}
