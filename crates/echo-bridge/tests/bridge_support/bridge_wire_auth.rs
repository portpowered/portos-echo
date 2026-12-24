//! T3 operator entrypoint tests consume the prebuilt binary, with isolated files.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

pub(super) fn token() -> String {
    let claims = json!({
        "exp": 4_000_000_000_u64,
        "https://api.openai.com/auth": {"chatgpt_account_id":"synthetic-account-1234"}, // lint-rules: allow-literal inert JWT claim key
    });
    format!("e30.{}.synthetic", URL_SAFE_NO_PAD.encode(claims.to_string()))
}

pub(super) fn config(directory: &Path, mode: &str, auth: &str) -> PathBuf {
    let template = include_str!("../../../../examples/bridge.example.toml")
        // These fixtures own reply/control behavior; wake tests exercise the chime.
        .replace("wake_earcon = true", "wake_earcon = false")
        .replace("echo.example.invalid", "127.0.0.1")
        .replace("0.0.0.0:16900", "127.0.0.1:0") // lint-rules: allow-literal replace inert example listener with loopback
        .replace("credentials/live.json", "credential")
        // Keep each persistent duplex run's post-reply listen short.
        .replace("session_listen_seconds = 15", "session_listen_seconds = 3")
        .replace("mode = \"chatgpt\"", &format!("mode = \"{mode}\"\nprotocol = \"live\""));
    let path = directory.join("bridge.toml");
    std::fs::write(&path, format!("{template}\n{auth}")).unwrap();
    path
}

pub(super) fn command(directory: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_echo-bridge"));
    command.current_dir(directory).args(args).kill_on_drop(true);
    command
}

pub(super) async fn invoke(directory: &Path, args: &[&str], code: i32, stdout: &str) {
    let output = tokio::time::timeout(OBSERVATION_TIMEOUT, command(directory, args).output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(code));
    assert!(output.stdout == stdout.as_bytes(), "operator output mismatch");
    let expected = match code {
        0 => "",
        2 => "echo-bridge: invalid input\n",
        _ => "echo-bridge: authorization\n",
    };
    assert!(output.stderr == expected.as_bytes(), "operator diagnostic mismatch");
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains(&token()),
        "credential disclosure"
    );
}

/// Reads one request a fake server must answer, panicking with `server` and the cause if none arrives.
pub(super) async fn request_body(stream: &mut tokio::net::TcpStream, server: &str) -> (String, String) {
    next_request(stream, server)
        .await
        .ok_or_else(|| format!("{server}: the bridge closed the connection before sending a request"))
        .unwrap()
}

/// Reads one HTTP request; `None` when the client closed the connection before sending a byte.
///
/// Embedded Codex drops an in-flight account read when the signed-in account changes
/// (`read_account` selects on the owner generation). A read dropped after connecting but
/// before writing closes an empty connection, and a long-lived fake must keep serving after it.
/// A request cut off part way is a real failure: the unwrap names the server and what arrived.
pub(super) async fn next_request(stream: &mut tokio::net::TcpStream, server: &str) -> Option<(String, String)> {
    use std::io::ErrorKind::{ConnectionReset, UnexpectedEof};
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let byte = match stream.read_u8().await {
            Err(error) if bytes.is_empty() && matches!(error.kind(), UnexpectedEof | ConnectionReset) => return None,
            read => read.map_err(|error| {
                format!(
                    "{server}: request header cut off after {} bytes ({error}); request line {:?}",
                    bytes.len(),
                    request_line(&bytes)
                )
            }),
        };
        bytes.push(byte.unwrap());
        assert!(bytes.len() < 16_384, "{server}: request header exceeds 16 KiB");
    }
    let header = String::from_utf8(bytes)
        .map_err(|_| format!("{server}: request header is not UTF-8"))
        .unwrap();
    let length: usize = header
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse().unwrap());
    assert!(length < 16_384, "{server}: request body exceeds 16 KiB");
    let mut body = vec![0; length];
    stream
        .read_exact(&mut body)
        .await
        .map_err(|error| {
            format!(
                "{server}: request body cut off ({error}); request line {:?}",
                request_line(header.as_bytes())
            )
        })
        .unwrap();
    let body = String::from_utf8(body)
        .map_err(|_| format!("{server}: request body is not UTF-8"))
        .unwrap();
    Some((header, body))
}

// Only the request line: headers carry (synthetic) bearer tokens.
fn request_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn fields(query: &str) -> std::collections::HashMap<String, String> {
    let mut url = reqwest::Url::parse("http://127.0.0.1/").unwrap();
    url.set_query(Some(query));
    url.query_pairs().into_owned().collect()
}

#[tokio::test]
#[ignore = "T3 requires prebuilt echo-bridge"]
async fn mcp_link_epoch_without_guard_is_refused_before_configuration_or_dial() {
    let directory = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = "http://127.0.0.1";
    let origin = format!("{base}:{}", listener.local_addr().unwrap().port());
    let args = [
        "--config",
        "absent",
        "--trace",
        "absent-trace",
        "--live-loopback",
        &origin,
        "--model-loopback",
        &origin,
        "--sim-epoch",
        "1800000000",
    ];
    invoke(directory.path(), &args, 2, "").await;
    assert!(!directory.path().join("absent-trace").exists());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    assert!(tokio::time::timeout(Duration::ZERO, listener.accept()).await.is_err());
}
