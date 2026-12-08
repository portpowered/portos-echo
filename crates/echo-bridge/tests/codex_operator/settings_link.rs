//! T3: real settings HTTP projects the same grant changed by operator HTTP.
use super::fixture::embedded_voice::EmbeddedVoice;
use super::*;
use echo_mcp_auth::mock::Mock;

mod cli_failures;
mod replacement;
pub(super) use replacement::{controlled_grant, replacement_grant};

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/settings HTTP"]
async fn t3_settings_runtime_projects_link_unlink_without_token_acquisition() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    let epoch = 1_800_000_000;
    let mock = Mock::bind_at_epoch(epoch).await.unwrap();
    mock.state.lock().unwrap().elapsed = Some(0);
    let path = fixture.root().join("trace");
    configure(&fixture, &mock.base);
    let mut process = spawn(&fixture, epoch);
    let _satellite = configured::embedded_ready(&fixture, &mut process).await;
    let address = screen_address(&path, 0).await;
    let mut screen = bridge_wire_screen::stream(&address.to_string()).await;
    assert_eq!(
        bridge_wire_screen::state(&mut screen).await,
        json!({"state":"setup","wifi":"unavailable","chatgpt":"done","portos":"todo"})
    );
    let client = reqwest::Client::new();
    snapshot(&client, address, &mock, "link_required").await;
    let url = operator_url(&path);
    let approve = async {
        while bridge_wire_screen::state(&mut screen).await["state"] != "link_code" {}
        mock.state.lock().unwrap().elapsed = Some(5);
        idle_probe::advance(&mut process, 5000).await;
    };
    tokio::join!(operate(&client, &url, "link", "linked"), approve);
    snapshot(&client, address, &mock, "linked").await;
    while bridge_wire_screen::state(&mut screen).await["state"] != "ready" {}
    assert_eq!(std::fs::read(fixture.root().join("setup_complete")).unwrap(), b"1");
    operate(&client, &url, "unlink", "unlinked").await;
    snapshot(&client, address, &mock, "link_required").await;
    assert_eq!(mock.state.lock().unwrap().generation, 1);
    drop(screen);
    finish(&fixture, &mut process).await;
}

fn configure(fixture: &EmbeddedVoice, issuer: &str) {
    configured::add_binary_home(fixture.root());
    let bytes = configured::configure_portos(fixture.root(), issuer);
    let text = String::from_utf8(bytes).unwrap().replace(
        r#"scopes = ["endpoint:read", "message:send"]"#,
        r#"scopes = ["endpoint:read"]"#,
    );
    std::fs::write(fixture.root().join("bridge.toml"), text).unwrap();
    std::fs::create_dir(fixture.root().join("agent-home")).unwrap();
}

fn spawn(fixture: &EmbeddedVoice, epoch: u64) -> Process {
    Process::spawn(
        fixture
            .command()
            .args(["--sim-clock", "--sim-epoch", &epoch.to_string()]),
    )
}

async fn finish(fixture: &EmbeddedVoice, process: &mut Process) {
    process.finish(0).await;
    assert_eq!(process.stderr().await, "");
    fixture.assert_released();
    let path = fixture.root().join("trace");
    presentation_released(&path, "chatgpt", true);
    assert!(
        trace(&path)
            .iter()
            .all(|row| row["event"] != "settings.restart_prepared")
    );
}

pub(super) fn operator_url(path: &std::path::Path) -> reqwest::Url {
    let rows = trace(path);
    let row = rows
        .iter()
        .find(|row| row["event"] == "mcp.operator.listening")
        .unwrap();
    let address = row["address"]
        .as_str()
        .unwrap()
        .parse::<std::net::SocketAddr>()
        .unwrap();
    assert_eq!(address.ip(), std::net::Ipv4Addr::LOCALHOST);
    let mut url = reqwest::Url::parse("http://127.0.0.1").unwrap();
    url.set_port(Some(address.port())).unwrap();
    url.set_path("/operator/mcp");
    url
}

struct PairedGrant<'a> {
    root: &'a Path,
    address: SocketAddr,
    mock: &'a echo_lab::lab_mcp::Fixture,
    client: reqwest::Client,
    captured: Vec<String>,
}

impl PairedGrant<'_> {
    fn post(&self, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(configured::settings_runtime_url(self.address, "/settings/v2/portos"))
            .json(body)
    }

    async fn capture(&mut self, request: reqwest::RequestBuilder, status: u16) -> Value {
        let response = request.send().await.unwrap();
        assert_eq!(response.status().as_u16(), status);
        let text = response.text().await.unwrap();
        let body = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap()
        };
        self.captured.push(text);
        body
    }

    async fn portos(&mut self) -> Value {
        let url = configured::settings_runtime_url(self.address, "/settings/v2");
        self.capture(self.client.get(url), 200).await["portos"].clone()
    }

    async fn begin(&mut self) -> u64 {
        assert_eq!(
            self.capture(self.post(&json!({"version":2,"operation":"link"})), 202)
                .await,
            json!({"version":2,"operation":"link"})
        );
        loop {
            let status = self.portos().await;
            assert_eq!(status["operation_state"], "linking");
            let Some(challenge) = status.get("challenge") else {
                continue;
            };
            let expires = challenge["expires_at_unix"].as_u64().unwrap();
            assert_eq!(
                challenge,
                &json!({"user_code":"TEST-CODE","verification_uri":format!("{}/approve",self.mock.base()),
                    "expires_at_unix":expires})
            );
            writeln!(std::io::stdout().lock(), "paired Port OS challenge: {challenge}").unwrap();
            return expires;
        }
    }

    async fn outcome(&mut self, operation: &str, expected: &str) -> Value {
        loop {
            let status = self.portos().await;
            if status["operation_state"] != operation {
                assert_eq!(status["operation_state"], expected);
                assert_eq!(status.get("challenge"), None);
                return status;
            }
        }
    }
}

async fn paired_grant_journey(expected: &str) {
    use echo_lab::lab_mcp::Fixture as MockPortos;
    let epoch = 1_800_000_000;
    let mock = MockPortos::bind(epoch).await.unwrap();
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    configure(&fixture, mock.base());
    std::fs::write(
        fixture.root().join("agent-home/settings.toml"),
        "[voice]\nsession_listen_seconds = 4\n",
    )
    .unwrap();
    let path = fixture.root().join("trace");
    let mut process = spawn(&fixture, epoch);
    let _satellite = configured::embedded_ready(&fixture, &mut process).await;
    let address = screen_address(&path, 0).await;
    let mut journey = PairedGrant {
        root: fixture.root(),
        address,
        mock: &mock,
        client: reqwest::Client::new(),
        captured: vec![],
    };
    tokio::time::timeout(OBSERVATION_TIMEOUT, async {
        if expected == "idle" {
            complete_link_unlink(&mut journey, &path, epoch, &mut process).await;
        } else {
            failed_link(&mut journey, epoch, expected, &mut process).await;
        }
    })
    .await
    .unwrap();

    finish(&fixture, &mut process).await;
    let reopened = echo_mcp_auth::AuthClient::open(echo_mcp_auth::AuthOptions {
        resource_url: format!("{}/mcp", mock.base()),
        client_id: "echo-lab".into(),
        scopes: vec!["endpoint:read".into()],
        storage_dir: fixture.root().join("grant"),
        request_timeout: Duration::from_secs(5),
    })
    .await
    .unwrap();
    assert!(!reopened.has_grant());
    mock.shutdown().await.unwrap();
}

async fn failed_link(journey: &mut PairedGrant<'_>, epoch: u64, state: &str, process: &mut Process) {
    use echo_lab::lab_mcp::Approval;
    assert_eq!(journey.begin().await, epoch + 1800);
    let seconds = if state == "denied" {
        journey.mock.approve(Approval::Denied).unwrap();
        5
    } else {
        1800
    };
    journey.mock.advance(seconds).unwrap();
    idle_probe::advance(process, seconds * 1000).await;
    let refused = journey.outcome("linking", state).await;
    assert_eq!(refused["link_status"], "link_required");
    let expected_expiry = epoch + seconds + 1800;
    assert_eq!(journey.begin().await, expected_expiry);
    assert_eq!(journey.mock.counts().unwrap().links, 2);
    writeln!(
        std::io::stdout().lock(),
        "Port OS {state}: challenge cleared; explicit retry admitted"
    )
    .unwrap();
}

async fn complete_link_unlink(journey: &mut PairedGrant<'_>, path: &Path, epoch: u64, process: &mut Process) {
    refuse_unpaired_link(journey).await;
    approve_paired_link(journey, path, epoch, process).await;
    let grant_path = journey.root.join("grant/grant.json");
    let grant: Value = serde_json::from_slice(&std::fs::read(&grant_path).unwrap()).unwrap();
    unlink_paired_grant(journey).await;
    let stored: Value = serde_json::from_slice(&std::fs::read(&grant_path).unwrap()).unwrap();
    assert_eq!(stored["grant"], Value::Null);
    assert_private(journey, path, &grant);
    writeln!(
        std::io::stdout().lock(),
        "Port OS: scopes=[endpoint:read] links=1 revokes=1 shared_slot=409 permission_save=409 overlay_unchanged=true restart_pending=false credential_matches=0 grant_present=false"
    )
    .unwrap();
}

async fn refuse_unpaired_link(journey: &mut PairedGrant<'_>) {
    let status = journey.portos().await;
    assert_eq!(status["link_status"], "link_required");
    assert_eq!(status["server"]["requested_scopes"], json!(["endpoint:read"]));
    let link = json!({"version":2,"operation":"link"});
    journey.capture(journey.post(&link).header("Origin", "null"), 403).await;
    let url = configured::settings_runtime_url(journey.address, "/settings/v2/portos");
    journey
        .capture(journey.client.post(url).query(&[("token", "wrong")]).json(&link), 401)
        .await;
    assert_eq!(journey.mock.counts().unwrap().links, 0);
}

async fn approve_paired_link(journey: &mut PairedGrant<'_>, path: &Path, epoch: u64, process: &mut Process) {
    use echo_lab::lab_mcp::Approval;
    assert_eq!(journey.begin().await, epoch + 1800);
    refuse_permission_save(journey).await;
    let duplicate = journey
        .capture(journey.post(&json!({"version":2,"operation":"link"})), 409)
        .await;
    assert_eq!(
        duplicate,
        json!({"version":2,"message":"A Port OS operation is already in progress."})
    );
    let cli = journey
        .client
        .post(operator_url(path))
        .bearer_auth("synthetic-screen-pair")
        .json(&json!({"operation":"unlink"}));
    journey.capture(cli, 409).await;
    journey.mock.approve(Approval::Approved).unwrap();
    journey.mock.advance(5).unwrap();
    idle_probe::advance(process, 5000).await;
    let linked = journey.outcome("linking", "idle").await;
    assert_eq!(linked["link_status"], "linked");
    assert_eq!(linked["server"]["granted_scopes"], json!(["endpoint:read"]));
}

async fn refuse_permission_save(journey: &mut PairedGrant<'_>) {
    let overlay = journey.root.join("agent-home/settings.toml");
    let bytes = std::fs::read(&overlay).unwrap();
    let url = configured::settings_runtime_url(journey.address, "/settings/v2");
    let before = journey.capture(journey.client.get(url.clone()), 200).await;
    let save = journey.client.patch(url.clone()).json(&json!({
        "version":2,"settings":{"portos":{"scopes":["endpoint:write"],"allow_tools":["control"]}}
    }));
    assert_eq!(
        journey.capture(save, 409).await,
        json!({"version":2,"message":"A Port OS operation is already in progress."})
    );
    let after = journey.capture(journey.client.get(url), 200).await;
    assert_eq!(after, before);
    assert_eq!(after["portos"]["operation_state"], "linking");
    assert_eq!(after["restart_pending"], false);
    assert_eq!(std::fs::read(overlay).unwrap(), bytes);
}

async fn unlink_paired_grant(journey: &mut PairedGrant<'_>) {
    let unconfirmed = journey.post(&json!({"version":2,"operation":"unlink","confirm":false}));
    journey.capture(unconfirmed, 400).await;
    assert_eq!(journey.mock.counts().unwrap().revokes, 0);
    let request = journey.post(&json!({"version":2,"operation":"unlink","confirm":true}));
    assert_eq!(
        journey.capture(request, 202).await,
        json!({"version":2,"operation":"unlink"})
    );
    let unlinked = journey.outcome("unlinking", "idle").await;
    assert_eq!(unlinked["link_status"], "link_required");
    assert_eq!(unlinked["server"]["granted_scopes"], json!([]));
    let counts = journey.mock.counts().unwrap();
    assert_eq!((counts.links, counts.revokes), (1, 1));
}

async fn wait_for_link(journey: &mut PairedGrant<'_>) {
    let mut reads = tokio::time::interval(Duration::from_millis(50));
    let mut status = journey.portos().await;
    while status["operation_state"] == "linking" {
        reads.tick().await;
        status = journey.portos().await;
    }
    assert_eq!(status["operation_state"], "idle");
    assert_eq!(status["link_status"], "linked");
    assert_eq!(status["server"]["granted_scopes"], json!(["endpoint:read"]));
    assert_eq!(status.get("challenge"), None);
}

fn assert_private(journey: &PairedGrant<'_>, path: &std::path::Path, stored: &Value) {
    let rows = std::fs::read_to_string(path).unwrap();
    for secret in [
        stored["grant"]["access_token"].as_str().unwrap(),
        stored["grant"]["refresh_token"].as_str().unwrap(),
        stored["private_key_jwk"]["d"].as_str().unwrap(),
        "synthetic-device-1",
    ] {
        assert!(!rows.contains(secret), "private grant material reached trace");
        assert!(
            journey.captured.iter().all(|body| !body.contains(secret)),
            "private grant material reached response"
        );
    }
    let operations = trace(path)
        .into_iter()
        .filter_map(|row| match row["event"].as_str()? {
            name @ ("mcp.link.started" | "mcp.link.approved" | "mcp.unlink.completed") => Some(name.to_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        operations,
        ["mcp.link.started", "mcp.link.approved", "mcp.unlink.completed"]
    );
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/settings HTTP"]
async fn t3_settings_v2_portos_shared_owner_and_private_grant() {
    paired_grant_journey("idle").await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/settings HTTP"]
async fn t3_settings_v2_portos_denial_clears_challenge() {
    paired_grant_journey("denied").await;
}

#[tokio::test]
#[ignore = "T3 uses the prebuilt embedded bridge and loopback OAuth/settings HTTP"]
async fn t3_settings_v2_portos_expiry_clears_challenge() {
    paired_grant_journey("expired").await;
}

async fn snapshot(client: &reqwest::Client, address: SocketAddr, mock: &Mock, expected: &str) {
    let requests = mock.state.lock().unwrap().requests.len();
    let response = client
        .get(configured::settings_runtime_url(address, "/settings/v1"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let snapshot: Value = response.json().await.unwrap();
    assert_eq!(snapshot["link_status"], expected);
    assert_eq!(mock.state.lock().unwrap().requests.len(), requests);
}

pub(super) async fn operate(client: &reqwest::Client, url: &reqwest::Url, operation: &str, expected: &str) {
    let response = client
        .post(url.clone())
        .bearer_auth("synthetic-screen-pair")
        .json(&json!({"operation":operation}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(response.json::<Value>().await.unwrap(), json!({"outcome":expected}));
}
