//! T3: paired V2 save and grant operations across a delivered bridge replacement.
use super::{restart, *};
use crate::codex_operator::{
    embedded_signin::{CODE, Issuer},
    fixture::embedded_voice::EmbeddedVoice,
};
use echo_lab::lab_mcp::Fixture as MockPortos;

const ACCOUNT_OVERLAY: &str = "[agent]\ndaily_request_cap = 8\n";
const LEGACY_CLI: &str = "port1/systems/zero/oauth-clients/command-line-interface";
const REGISTERED_CLIENT: &str = "synthetic-echo-registration";

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and loopback OAuth"]
async fn t3_settings_v2_portos_advises_relink_until_own_client_is_committed() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let mock = echo_mcp_auth::mock::Mock::bind().await.unwrap();
    prepare_legacy_grant(fixture.root(), &mock).await;
    let base = configure(fixture.root(), &mock.base);
    let base = String::from_utf8(base)
        .unwrap()
        .replace("client_id = \"echo-lab\"\n", "")
        .replace(
            r#"scopes = ["endpoint:read", "message:send"]"#,
            r#"scopes = ["endpoint:read"]"#,
        );
    std::fs::write(fixture.root().join("bridge.toml"), base).unwrap();
    std::fs::create_dir(fixture.root().join("agent-home")).unwrap();

    let mut process = Process::spawn(&mut fixture.command());
    let _satellite = restart::embedded_ready(&fixture, &mut process).await;
    relink_with_settings(screen_address(&fixture.root().join("trace"), 0).await, &mock).await;
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    fixture.assert_released();
}

async fn prepare_legacy_grant(root: &Path, mock: &echo_mcp_auth::mock::Mock) {
    let resource = format!("{}/mcp", mock.base);
    let mut metadata = echo_mcp_auth::mock::metadata(&mock.base);
    metadata["registration_endpoint"] = format!("{}/register", mock.base).into();
    {
        let mut state = mock.state.lock().unwrap();
        state.metadata = Some(metadata);
        state.fault = Some(("/register".into(), 201, json!({"client_id":REGISTERED_CLIENT})));
    }
    let auth = echo_mcp_auth::AuthClient::open(echo_mcp_auth::AuthOptions {
        resource_url: resource,
        client_id: LEGACY_CLI.into(),
        scopes: vec!["endpoint:read".into()],
        storage_dir: root.join("grant"),
        request_timeout: Duration::from_secs(5),
    })
    .await
    .unwrap();
    let instructions = auth.begin_link().await.unwrap();
    auth.await_approval(instructions).await.unwrap();
}

async fn relink_with_settings(address: SocketAddr, mock: &echo_mcp_auth::mock::Mock) {
    let client = reqwest::Client::new();
    let url = settings_runtime_url(address, "/settings/v2");
    let requests = mock.state.lock().unwrap().requests.len();
    let legacy = legacy_portos_snapshot(&client, &url).await;
    assert_eq!(mock.state.lock().unwrap().requests.len(), requests);

    let pending = start_portos_relink(address, &client, &url).await;
    let linked = approved_portos_snapshot(&client, &url).await;

    assert_client_identity_omitted(&[legacy, pending, linked]);
    assert_registered_client_used(mock, requests);
    writeln!(
        std::io::stdout().lock(),
        "Port OS Settings: legacy advice=true, pending advice=true, approved advice=omitted, client identifiers=0"
    )
    .unwrap();
}

async fn legacy_portos_snapshot(client: &reqwest::Client, url: &reqwest::Url) -> Value {
    let mut unpaired = url.clone();
    unpaired.set_query(None);
    assert_eq!(client.get(unpaired).send().await.unwrap().status(), 401);
    let legacy = snapshot(client, url).await;
    assert_eq!(legacy["portos"]["link_status"], "linked");
    assert_eq!(legacy["portos"]["server"]["granted_scopes"], json!(["endpoint:read"]));
    assert_eq!(legacy["portos"]["relink_advised"], true);
    legacy
}

async fn start_portos_relink(address: SocketAddr, client: &reqwest::Client, url: &reqwest::Url) -> Value {
    let operation = settings_runtime_url(address, "/settings/v2/portos");
    let response = client
        .post(operation)
        .json(&json!({"version":2,"operation":"link"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let pending = wait_account(client, url, |value| value["portos"].get("challenge").is_some()).await;
    assert_eq!(pending["portos"]["operation_state"], "linking");
    assert_eq!(pending["portos"]["relink_advised"], true);
    pending
}

async fn approved_portos_snapshot(client: &reqwest::Client, url: &reqwest::Url) -> Value {
    let linked = wait_account(client, url, |value| value["portos"]["operation_state"] != "linking").await;
    assert_eq!(linked["portos"]["operation_state"], "idle");
    assert_eq!(linked["portos"]["link_status"], "linked");
    assert_eq!(linked["portos"]["server"]["granted_scopes"], json!(["endpoint:read"]));
    assert_eq!(linked["portos"].get("relink_advised"), None);
    assert_eq!(linked["portos"].get("challenge"), None);
    linked
}

fn assert_client_identity_omitted(snapshots: &[Value]) {
    for value in snapshots {
        let body = value.to_string();
        for private in [LEGACY_CLI, REGISTERED_CLIENT, "client_id"] {
            assert!(!body.contains(private), "client identity reached Settings");
        }
    }
}

fn assert_registered_client_used(mock: &echo_mcp_auth::mock::Mock, requests: usize) {
    let state = mock.state.lock().unwrap();
    assert_eq!(
        state.requests[requests..]
            .iter()
            .map(|request| request.path.as_str())
            .collect::<Vec<_>>(),
        ["/register", "/custom/link", "/custom/token"]
    );
    assert_eq!(state.requests[requests + 2].form["client_id"], REGISTERED_CLIENT);
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and loopback OAuth"]
async fn t3_settings_v2_restart_installs_overlay_and_links_with_saved_scopes() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let epoch = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let mock = MockPortos::bind(epoch).await.unwrap();
    let base = configure(fixture.root(), mock.base());
    let home = fixture.root().join("agent-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("settings.toml"), "[voice]\nsession_listen_seconds = 4\n").unwrap();
    let mut process = Process::spawn(&mut fixture.command());
    let pid = process.child.id().unwrap();
    let mut old_satellite = restart::embedded_ready(&fixture, &mut process).await;
    let identity = restart::process_identity(pid);
    let path = fixture.root().join("trace");
    let url = settings_runtime_url(screen_address(&path, 0).await, "/settings/v2");
    let client = reqwest::Client::new();
    let before = leaves(&snapshot(&client, &url).await);
    assert_eq!(
        before,
        json!([
            "live",
            "original-runner",
            "500",
            ["endpoint:read", "message:send"],
            ["endpoint_query", "control"]
        ])
    );
    save(&client, &url).await;
    let replacement = restart::embedded_ready(&fixture, &mut process).await;
    assert_eq!(process.child.id(), Some(pid));
    assert_eq!(restart::process_identity(pid), identity);
    tokio::time::timeout(OBSERVATION_TIMEOUT, old_satellite.read_to_end(&mut vec![]))
        .await
        .unwrap()
        .unwrap();
    let address = screen_address(&path, 1).await;
    let url = settings_runtime_url(address, "/settings/v2");
    let active = snapshot(&client, &url).await;
    assert_eq!(active["restart_pending"], false);
    let after = leaves(&active);
    assert_eq!(
        after,
        json!(["cached", "synthetic-runner", "6", ["endpoint:read"], ["endpoint_query"]])
    );
    assert_eq!(active["settings"]["voice"]["session_listen_seconds"], 4);
    overlay(fixture.root(), &home, &base);
    tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        super::super::settings_link::replacement_grant(fixture.root(), address, &mock, epoch),
    )
    .await
    .unwrap();
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    fixture.assert_released();
    restart::assert_idle_restart_trace(&path);
    mock.shutdown().await.unwrap();
    drop(replacement);
    writeln!(std::io::stdout().lock(),
        "Settings V2: before={before} after={after} ready_generations=2 same_pid=true mode=0600 temp_siblings=0 base_bytes_equal=true links=1 revokes=1 grant_present=false shutdown=0"
    ).unwrap();
}

async fn save(client: &reqwest::Client, url: &reqwest::Url) {
    let receipt = client
        .patch(url.clone())
        .json(&json!({
            "version":2,
            "settings":{
                "codex":{"web_search":"cached","delegate_model":"synthetic-runner"},
                "agent":{"daily_request_cap":"6"},
                "portos":{"scopes":["endpoint:read"],"allow_tools":["endpoint_query"]}
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(receipt.status(), reqwest::StatusCode::OK);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"version":2,"restart_pending":true})
    );
}

fn configure(root: &Path, issuer: &str) -> Vec<u8> {
    restart::add_binary_home(root);
    configure_portos(root, issuer)
}

pub(in crate::codex_operator) fn configure_portos(root: &Path, issuer: &str) -> Vec<u8> {
    let path = root.join("bridge.toml");
    let grant = root.join("grant");
    let mcp = format!(
        r#"client_id = "echo-lab"
state_dir = {grant:?}
operator_listen = "127.0.0.1:0"
scopes = ["endpoint:read", "message:send"]

[[mcp.server]]
name = "local"
url = "{issuer}/mcp"
auth = "portos_device_code"
allow_tools = ["endpoint_query", "control"]"#
    );
    let base = std::fs::read_to_string(&path)
        .unwrap()
        .replace("server = []", &mcp)
        .replace(
            "\n[codex]\n",
            "\n[codex]\nweb_search = 'live'\ndelegate_model = 'original-runner'\n",
        )
        .into_bytes();
    std::fs::write(path, &base).unwrap();
    base
}

async fn snapshot(client: &reqwest::Client, url: &reqwest::Url) -> Value {
    let response = client.get(url.clone()).send().await.unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let value = response.json::<Value>().await.unwrap();
    assert_eq!(value["version"], 2);
    value
}

fn leaves(snapshot: &Value) -> Value {
    json!([
        snapshot["settings"]["codex"]["web_search"],
        snapshot["settings"]["codex"]["delegate_model"],
        snapshot["settings"]["agent"]["daily_request_cap"],
        snapshot["portos"]["server"]["requested_scopes"],
        snapshot["portos"]["server"]["allow_tools"],
    ])
}

fn overlay(root: &Path, home: &Path, base: &[u8]) {
    assert_eq!(std::fs::read(root.join("bridge.toml")).unwrap(), base);
    let path = home.join("settings.toml");
    restart::owner_only(&path);
    let decode = |text: &str| echo_config::SettingsOverlay::from_toml_str(text).unwrap();
    let expected = decode(
        r#"[codex]
web_search = "cached"
delegate_model = "synthetic-runner"
[agent]
daily_request_cap = 6
[mcp]
scopes = ["endpoint:read"]
[[mcp.server]]
name = "local"
allow_tools = ["endpoint_query"]
[voice]
session_listen_seconds = 4"#,
    );
    assert_eq!(decode(&std::fs::read_to_string(path).unwrap()), expected);
    for entry in std::fs::read_dir(home).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_string_lossy().starts_with(".screen-save-"));
    }
}

#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge and loopback OAuth"]
async fn t3_settings_account_changes_reuse_the_credential_owners() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let issuer = Issuer::bind().await;
    let epoch = 1_800_000_000;
    let mock = MockPortos::bind(epoch).await.unwrap();
    let base = configure(fixture.root(), mock.base());
    let base = String::from_utf8(base).unwrap().replace(
        r#"scopes = ["endpoint:read", "message:send"]"#,
        r#"scopes = ["endpoint:read"]"#,
    );
    std::fs::write(fixture.root().join("bridge.toml"), base).unwrap();
    let overlay = fixture.root().join("agent-home/settings.toml");
    std::fs::create_dir(overlay.parent().unwrap()).unwrap();
    std::fs::write(&overlay, ACCOUNT_OVERLAY).unwrap();
    let mut command = fixture.command();
    issuer.configure_login(&mut command);
    let mut process = Process::spawn(command.args(["--sim-clock", "--sim-epoch", &epoch.to_string()]));
    let mut first = restart::embedded_ready(&fixture, &mut process).await;
    let address = screen_address(&fixture.root().join("trace"), 0).await;
    let url = settings_runtime_url(address, "/settings/v2/openai");
    let client = reqwest::Client::new();
    assert_fixed_clock_save_refused(address, &client, &overlay).await;
    assert_eq!(
        snapshot(&client, &url).await,
        json!({"version":2,"link_status":"linked","operation_state":"idle"})
    );
    unlink_openai(&client, &url, fixture.satellite.local_addr().unwrap().port()).await;
    let signed_out = wait_account(&client, &url, |state| state["link_status"] == "link_required").await;
    assert_eq!(
        signed_out,
        json!({"version":2,"link_status":"link_required","operation_state":"idle"})
    );
    tokio::time::timeout(OBSERVATION_TIMEOUT, first.read_to_end(&mut vec![]))
        .await
        .unwrap()
        .unwrap();
    // The running bridge can reacquire its home to check the signed-out account.
    assert!(!fixture.home().join("auth.json").exists());
    tokio::time::timeout(
        OBSERVATION_TIMEOUT,
        super::super::settings_link::controlled_grant(fixture.root(), address, &mock, epoch, &mut process),
    )
    .await
    .unwrap();
    let grant = link_openai(&issuer, &client, &url, &mut process, epoch + 305).await;
    let second = restart::embedded_ready(&fixture, &mut process).await;
    assert_eq!(
        snapshot(&client, &url).await,
        json!({"version":2,"link_status":"linked","operation_state":"idle"})
    );
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    drop(second);
    fixture.assert_issued_auth(&grant);
    issuer.assert_no_extra_requests().await;
    mock.shutdown().await.unwrap();
    assert_account_owner_receipts(fixture.root(), &grant, &issuer.verification_uri());
}

async fn assert_fixed_clock_save_refused(address: SocketAddr, client: &reqwest::Client, overlay: &Path) {
    let v2 = settings_runtime_url(address, "/settings/v2");
    let before = snapshot(client, &v2).await;
    assert_eq!(before["restart_pending"], false);
    assert_eq!(before["settings"]["agent"]["daily_request_cap"], "8");
    for (request, version) in [
        (client.patch(v2.clone()), 2),
        (client.post(settings_runtime_url(address, "/settings/v1")), 1),
    ] {
        let response = request
            .json(&json!({"version":version,"settings":{"agent":{"daily_request_cap":"6"}}}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.bytes().await.unwrap().as_ref(), b"");
        assert_eq!(std::fs::read(overlay).unwrap(), ACCOUNT_OVERLAY.as_bytes());
        assert_eq!(snapshot(client, &v2).await, before);
    }
    assert_fixed_clock_noop_accepted(client, v2).await;
    writeln!(
        std::io::stdout().lock(),
        "Fixed clock: V2 PATCH=503 V1 POST=503 overlay_unchanged=true daily_request_cap=8 restart_pending=false noop=200"
    )
    .unwrap();
}

async fn assert_fixed_clock_noop_accepted(client: &reqwest::Client, v2: reqwest::Url) {
    let noop = client
        .patch(v2)
        .json(&json!({"version":2,"settings":{"agent":{"daily_request_cap":"8"}}}))
        .send()
        .await
        .unwrap();
    assert_eq!(noop.status(), reqwest::StatusCode::OK);
    let receipt = noop.json::<Value>().await.unwrap();
    assert_eq!(receipt, json!({"version":2,"restart_pending":false}));
}

fn assert_account_owner_receipts(root: &Path, issued: &Value, issuer_uri: &str) {
    let rows = trace(&root.join("trace"));
    for (event, expected) in [
        ("settings.reexec_pending", 0),
        ("settings.restart_prepared", 0),
        ("auth.signin_started", 1),
        ("auth.signin_completed", 1),
        ("auth.signout_requested", 1),
        ("auth.signed_out", 1),
        ("auth.signout_failed", 0),
        ("bridge.ready", 2),
        ("mcp.operator.listening", 1),
    ] {
        assert_eq!(
            rows.iter().filter(|row| row["event"] == event).count(),
            expected,
            "{event}"
        );
    }
    let trace = serde_json::to_string(&rows).unwrap();
    for private in [
        issued["access_token"].as_str().unwrap(),
        issued["refresh_token"].as_str().unwrap(),
        "local@example.invalid",
        issuer_uri,
        "TEST-CODE",
    ] {
        assert!(!trace.contains(private));
    }
    writeln!(std::io::stdout().lock(),
        "OpenAI: linked -> link_required -> linked, login=1, Wyoming generations=2. Port OS linked and revoked while OpenAI was signed out, with one grant owner."
    ).unwrap();
}

async fn unlink_openai(client: &reqwest::Client, url: &reqwest::Url, wyoming_port: u16) {
    let unlink = |confirm| {
        client
            .post(url.clone())
            .json(&json!({"version":2,"operation":"unlink","confirm":confirm}))
    };
    assert_eq!(
        unlink(false).send().await.unwrap().status(),
        reqwest::StatusCode::BAD_REQUEST
    );
    let mut foreign = url.clone();
    foreign.set_port(Some(wyoming_port)).unwrap();
    assert_ne!(foreign.origin(), url.origin());
    assert_eq!(
        unlink(true)
            .header("origin", foreign.origin().ascii_serialization())
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::FORBIDDEN
    );
    let receipt = unlink(true).send().await.unwrap();
    assert_eq!(receipt.status(), reqwest::StatusCode::ACCEPTED);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"version":2,"operation":"unlink"})
    );
}

async fn link_openai(
    issuer: &Issuer,
    client: &reqwest::Client,
    url: &reqwest::Url,
    process: &mut Process,
    expires_at_unix: u64,
) -> Value {
    let start = || client.post(url.clone()).json(&json!({"version":2,"operation":"link"}));
    let receipt = start().send().await.unwrap();
    assert_eq!(receipt.status(), reqwest::StatusCode::ACCEPTED);
    assert_eq!(
        receipt.json::<Value>().await.unwrap(),
        json!({"version":2,"operation":"link"})
    );
    issuer.issue_code(process).await;
    let value = wait_account(client, url, |state| state.get("challenge").is_some()).await;
    assert_eq!(value["operation_state"], "linking");
    assert_eq!(
        value["challenge"],
        json!({
            "verification_uri":issuer.verification_uri(),"user_code":CODE,"expires_at_unix":expires_at_unix
        })
    );
    assert_eq!(start().send().await.unwrap().status(), reqwest::StatusCode::CONFLICT);
    let poll = issuer.poll_login(process).await;
    issuer.exchange(poll, process).await
}

async fn wait_account(client: &reqwest::Client, url: &reqwest::Url, ready: impl Fn(&Value) -> bool) -> Value {
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        let mut interval = tokio::time::interval(crate::POLL_INTERVAL);
        loop {
            interval.tick().await;
            let value = snapshot(client, url).await;
            if ready(&value) {
                return value;
            }
        }
    })
    .await
    .unwrap()
}
