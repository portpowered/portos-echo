//! Executable account discovery with a local-only backend and inert store.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpSocket, TcpStream};

fn auth() -> Vec<u8> {
    let claims = json!({"exp":4_000_000_000_u64,"email":"local@example.invalid",
        "https://api.openai.com/auth":{"chatgpt_account_id":"synthetic-local","chatgpt_plan_type":"plus"}}); // lint-rules: allow-literal inert synthetic JWT claim key
    let token = format!("e30.{}.synthetic", URL_SAFE_NO_PAD.encode(claims.to_string()));
    serde_json::to_vec(&json!({"auth_mode":"chatgpt","OPENAI_API_KEY":null,
        "tokens":{"id_token":token,"access_token":token,"refresh_token":"synthetic-refresh",
            "account_id":"synthetic-local"},"last_refresh":"2096-01-01T00:00:00Z"}))
    .unwrap()
}

fn rows(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
#[allow(clippy::disallowed_methods, reason = "Host time for test")]
async fn event(path: &Path, name: &str) {
    let ceiling = std::time::Instant::now();
    while !rows(path).iter().any(|row| row["event"] == name) {
        assert!(
            ceiling.elapsed() < Duration::from_secs(8),
            "waiting for {name}: {:?}",
            rows(path)
        );
        tokio::task::yield_now().await;
    }
}
async fn health(path: &Path) -> Value {
    let rows = rows(path);
    let addr = rows.iter().find(|row| row["event"] == "bridge.started").unwrap()["health_addr"]
        .as_str()
        .unwrap();
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("http://{addr}/healthz")) // lint-rules: allow-literal address obtained from an owned IPv4 loopback listener
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn configure(root: &Path, port: u16, origin: &str) -> (CodexConfig, Vec<u8>) {
    let codex = voice::configure(root, port);
    let home = codex.home.as_ref().unwrap();
    let lease = auth::chatgpt_home(home);
    let auth = auth();
    std::fs::write(lease.path().join("auth.json"), &auth).unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!("chatgpt_base_url = '{origin}/backend-api/'\n"),
    )
    .unwrap();
    let path = root.join("bridge.toml");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("mode = \"api_key\"", "mode = \"chatgpt\"");
    std::fs::write(path, text).unwrap();
    (codex, auth)
}

#[derive(Default)]
struct Ledger {
    accounts: std::sync::atomic::AtomicUsize,
    refreshes: std::sync::atomic::AtomicUsize,
}

async fn request_path(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(stream.read_u8().await.unwrap());
        assert!(request.len() < 16384);
    }
    let request = String::from_utf8(request).unwrap();
    let length = request
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());
    assert!(length < 16384);
    stream.read_exact(&mut vec![0; length]).await.unwrap();
    request.lines().next().unwrap().to_owned()
}

async fn serve(mut stream: TcpStream, unauthorized: bool, ledger: &Ledger) {
    use std::sync::atomic::Ordering;
    let first = request_path(&mut stream).await;
    let accounts = first.starts_with("GET /backend-api/wham/accounts/check ");
    let refresh = first == "POST /token HTTP/1.1";
    assert!(
        accounts || refresh || first.starts_with("GET /backend-api/wham/config/bundle "),
        "unexpected provider path"
    );
    ledger.accounts.fetch_add(usize::from(accounts), Ordering::SeqCst);
    ledger.refreshes.fetch_add(usize::from(refresh), Ordering::SeqCst);
    let (status, body) = if refresh {
        ("401 Unauthorized", json!({"error":"invalid_grant"}))
    } else if accounts && unauthorized {
        ("401 Unauthorized", json!({}))
    } else if accounts {
        (
            "200 OK",
            json!({"accounts":[{"id":"synthetic-local",
        "workspace_backend_origin":"https://chatgpt.com","account_routing_override":"NO_CONSTRAINT"}]}), // lint-rules: allow-literal inert pin routing metadata; all HTTP uses LocalRoutes proxy
        )
    } else {
        ("200 OK", json!({"requirements_toml":{}}))
    };
    let body = body.to_string();
    stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
}

async fn serve_all(listener: TcpListener, unauthorized: bool, ledger: std::sync::Arc<Ledger>) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        serve(stream, unauthorized, &ledger).await;
    }
}

#[tokio::test]
async fn startup_network_actual_pin_refusal_recovers_and_unauthorized_still_relinks() {
    for unauthorized in [false, true] {
        tokio::time::timeout(Duration::from_secs(13), exercise(unauthorized))
            .await
            .unwrap();
    }
}

async fn exercise(unauthorized: bool) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let satellite = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reserved = TcpSocket::new_v4().unwrap();
    reserved.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = reserved.local_addr().unwrap();
    let origin = format!("http://{address}"); // lint-rules: allow-literal address obtained from an owned IPv4 loopback listener
    let (config, auth) = configure(root, satellite.local_addr().unwrap().port(), &origin);
    let mut bridge = voice::launch(root, &origin);
    let mut stdin = bridge.stdin.take().unwrap();
    let mut stdout = BufReader::new(bridge.stdout.take().unwrap()).lines();
    let path = root.join("trace");
    event(&path, "bridge.recovering").await;
    assert_no_dial(&satellite).await;
    let state = health(&path).await;
    assert_eq!(state["relink_required"], false);
    assert_eq!(state["startup_waiting_reason"], "dependency_unavailable");
    let ledger = std::sync::Arc::new(Ledger::default());
    let provider = tokio::spawn(serve_all(reserved.listen(16).unwrap(), unauthorized, ledger.clone()));
    advance_retry(&mut stdin, &mut stdout).await;
    let stream = assert_admission(&path, &satellite, &mut stdout, unauthorized, &ledger).await;
    drop(stdin);
    let output = bridge.wait_with_output().await.unwrap();
    assert_eq!(
        output.status.code(),
        Some(i32::from(unauthorized)),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    drop(stream);
    provider.abort();
    let _ = provider.await;
    let home = config.home.unwrap();
    assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), auth);
    drop(auth::chatgpt_home(&home));
    assert_trace(&path, unauthorized);
}

fn assert_trace(path: &Path, unauthorized: bool) {
    let rows = rows(path);
    let count = |name: &str| rows.iter().filter(|row| row["event"] == name).count();
    assert_eq!(count("bridge.recovering"), 1);
    assert_eq!(count("bridge.ready"), usize::from(!unauthorized));
    assert_eq!(count("auth.relink_required"), usize::from(unauthorized));
    assert_eq!(count("health.released"), 1);
    assert_eq!(count("screen.released"), 1);
}

async fn advance_retry(stdin: &mut tokio::process::ChildStdin, stdout: &mut Lines<BufReader<ChildStdout>>) {
    // Cross the timer wheel's millisecond rounding at the 1 s retry boundary.
    stdin
        .write_all(b"{\"action\":\"advance_clock\",\"milliseconds\":1001}\n")
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&stdout.next_line().await.unwrap().unwrap()).unwrap(),
        json!({"event":"bridge.clock_advanced","milliseconds":1001}),
    );
}

async fn assert_admission(
    path: &Path,
    satellite: &TcpListener,
    stdout: &mut Lines<BufReader<ChildStdout>>,
    unauthorized: bool,
    ledger: &Ledger,
) -> Option<TcpStream> {
    let stream = if unauthorized {
        assert_no_dial(satellite).await;
        None
    } else {
        let mut stream = satellite.accept().await.unwrap().0;
        voice::ready_device(&mut stream, stdout).await;
        Some(stream)
    };
    event(
        path,
        if unauthorized {
            "auth.relink_required"
        } else {
            "bridge.ready"
        },
    )
    .await;
    let state = health(path).await;
    assert_eq!(state["relink_required"], unauthorized);
    assert!(state.get("startup_waiting_reason").is_none());
    if unauthorized {
        assert_no_dial(satellite).await;
    }
    assert!(ledger.accounts.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    assert_eq!(
        ledger.refreshes.load(std::sync::atomic::Ordering::SeqCst) != 0,
        unauthorized
    );
    stream
}

async fn assert_no_dial(listener: &TcpListener) {
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(listener.poll_accept(cx).is_pending())).await);
}
