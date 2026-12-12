//! T3 local HTTPS peer and grant fixtures for echo-bridge's MCP trust tests. The
//! peer's private certificates are generated per test, never committed.
use crate::bridge_mcp::{Runtime, Token};
use echo_mcp_client::{McpClient, McpError};
use std::time::Duration;

/// T3 local HTTPS peer. Private certificates are generated per test, never committed.
pub(crate) struct TlsPeer {
    pub directory: tempfile::TempDir,
    child: tokio::process::Child,
    output: tokio::io::BufReader<tokio::process::ChildStdout>,
    pub config: echo_config::BridgeConfig,
}

impl TlsPeer {
    pub async fn start(wrong_hostname: bool) -> Self {
        Self::with_scopes(wrong_hostname, vec!["endpoint:read".into()]).await
    }

    pub async fn with_scopes(wrong_hostname: bool, scopes: Vec<String>) -> Self {
        Self::start_with_catalog(wrong_hostname, scopes, false).await
    }

    pub async fn start_with_catalog(wrong_hostname: bool, scopes: Vec<String>, full_catalog: bool) -> Self {
        use tokio::io::AsyncBufReadExt;
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        certificate(root, wrong_hostname);
        let mut child = tokio::process::Command::new("python3")
            .args([
                "-u",
                "-c",
                TLS_PEER,
                &scopes.join(" "),
                if full_catalog { "full" } else { "query" },
            ])
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).await.unwrap();
        let port: u16 = line.trim().parse().unwrap();
        let mut config =
            echo_config::BridgeConfig::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bridge.echo.toml"))
                .unwrap();
        let origin = "https://127.0.0.1";
        config.mcp.server[0].url = format!("{origin}:{port}/mcp");
        config.mcp.client_id = Some("synthetic-cli".into());
        config.mcp.scopes = scopes;
        config.mcp.state_dir = Some(root.join("grant"));
        config.mcp.operator_listen = ([127, 0, 0, 1], 0).into();
        config.codex.ca_file = Some(root.join("ca.pem"));
        config.screen.pairing_token_file = root.join("pair");
        std::fs::write(&config.screen.pairing_token_file, "synthetic-owner").unwrap();
        config.audit.log_dir = root.join("audit");
        Self {
            directory,
            child,
            output,
            config,
        }
    }

    pub async fn finish(mut self) -> serde_json::Value {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        self.child.stdin.take().unwrap().write_all(b"stop\n").await.unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).await.unwrap();
        assert!(self.child.wait().await.unwrap().success());
        serde_json::from_str(&line).unwrap()
    }

    pub async fn pending(&mut self) {
        use tokio::io::AsyncBufReadExt;
        let mut line = String::new();
        self.output.read_line(&mut line).await.unwrap();
        assert_eq!(line.trim(), "pending");
    }

    pub async fn release(&mut self) {
        use tokio::io::AsyncWriteExt;
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(b"release\n")
            .await
            .unwrap();
    }
}

pub(crate) fn certificate(root: &std::path::Path, wrong_hostname: bool) {
    let san = if wrong_hostname {
        "DNS:unrelated.invalid"
    } else {
        "IP:127.0.0.1"
    };
    let cert = std::process::Command::new("openssl")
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
            &format!("subjectAltName={san}"),
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-keyout",
            "key.pem",
            "-out",
            "ca.pem",
        ])
        .output()
        .unwrap();
    assert!(cert.status.success(), "{}", String::from_utf8_lossy(&cert.stderr));
}

const TLS_PEER: &str = include_str!("bridge_tls_peer/tls_peer.py");

pub(crate) async fn approve(owner: &Runtime) {
    let link = owner.grant.auth_client().begin_link().await.unwrap();
    assert_eq!(link.user_code, "TEST-CODE");
    let grant = owner.grant.clone();
    let task = tokio::spawn(async move { grant.auth_client().await_approval(link).await });
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(1)).await;
    task.await.unwrap().unwrap();
}

#[cfg(unix)]
pub(crate) fn assert_private(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

pub(crate) async fn assert_mcp_trust_refused(owner: &Runtime, config: &echo_config::BridgeConfig) {
    let unrelated = TlsPeer::start(false).await;
    let wrong_host = TlsPeer::start(true).await;
    let roots = std::fs::read(unrelated.config.codex.ca_file.as_ref().unwrap()).unwrap();
    let grant = owner.grant.clone();
    let server = config.mcp.server[0].clone();
    for pem in [None, Some(roots.as_slice())] {
        let host = McpClient::with_ca(
            server.clone(),
            Token::new(server.clone(), Some(grant.clone())),
            Duration::from_secs(5),
            pem,
        )
        .unwrap();
        assert_eq!(host.list().await.err(), Some(McpError::Transport));
    }
    for pem in [
        b"".as_slice(),
        b"not PEM",
        b"-----BEGIN CERTIFICATE-----\nbad\n-----END CERTIFICATE-----",
    ] {
        let host = McpClient::with_ca(
            server.clone(),
            Token::new(server.clone(), Some(grant.clone())),
            Duration::from_secs(5),
            Some(pem),
        );
        assert_eq!(host.err(), Some(McpError::InvalidConfiguration));
    }
    let server = wrong_host.config.mcp.server[0].clone();
    let pem = std::fs::read(wrong_host.config.codex.ca_file.as_ref().unwrap()).unwrap();
    let host = McpClient::with_ca(
        server.clone(),
        Token::new(server, Some(grant)),
        Duration::from_secs(5),
        Some(&pem),
    )
    .unwrap();
    assert_eq!(host.list().await.err(), Some(McpError::Transport));
    let zero = serde_json::json!({"link":0,"token":0,"catalog":0,"query":0});
    assert_eq!(unrelated.finish().await, zero);
    assert_eq!(wrong_host.finish().await, zero);
}

pub(crate) fn assert_tool_receipts(path: &std::path::Path, attempts: &[&str], completed: &[(u64, &str)]) {
    use serde_json::{Value, json};
    let raw = std::fs::read_to_string(path).unwrap();
    assert_eq!(raw.matches("synthetic-query-result").count(), 0);
    let rows: Vec<Value> = raw.lines().map(|row| serde_json::from_str(row).unwrap()).collect();
    let mut receipts: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "mcp.tool.completed")
        .cloned()
        .collect();
    for receipt in &mut receipts {
        receipt["elapsed_ms"] = json!(0);
    }
    assert_eq!(
        receipts,
        completed
            .iter()
            .map(|(ordinal, outcome)| json!({
                "event":"mcp.tool.completed","server":"portos","name":"endpoint_query",
                "attempt_count":ordinal,"outcome":outcome,"elapsed_ms":0,"provider_auth_mode":"api_key"
            }))
            .collect::<Vec<_>>()
    );
    let calls: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "tools/call")
        .map(|row| row["call_id"].clone())
        .collect();
    assert_eq!(calls, attempts.iter().map(|id| json!(id)).collect::<Vec<_>>());
    let mut catalogs: Vec<_> = rows
        .iter()
        .filter(|row| row["event"] == "mcp.tools_list.completed")
        .cloned()
        .collect();
    for catalog in &mut catalogs {
        catalog["elapsed_ms"] = json!(0);
    }
    assert_eq!(
        catalogs,
        vec![json!({"event":"mcp.tools_list.completed","server":"portos",
        "outcome":"success","count":1,"elapsed_ms":0,"provider_auth_mode":"api_key"})]
    );
}
