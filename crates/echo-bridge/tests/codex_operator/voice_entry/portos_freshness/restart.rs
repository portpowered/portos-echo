//! T3: one loopback issuer survives fresh bridge processes and offline restores.
use super::*;
use crate::codex_operator::{configured::settings_runtime_url, fixture::screen_address};

const GUARD: &str = "last-good/portos-freshness.json";
const GUARD_SCOPE: &str = "last-good/portos-freshness.scope";
const RESTORE: &[&str] = &["state", "restore", "--config", "bridge.toml", "--last-good"];
const OTHER_ITEMS: &str = "config screen_pairing chatgpt_auth codex_installation settings";
const ALL_ITEMS: &str = "config screen_pairing portos_grant chatgpt_auth codex_installation settings";

fn legacy_record(path: &Path) -> Vec<u8> {
    let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("grant_generation").unwrap();
    serde_json::to_vec(&record).unwrap()
}

struct Journey {
    fixture: EmbeddedVoice,
    issuer: Issuer,
    client: reqwest::Client,
}

impl Journey {
    async fn paired() -> Self {
        let fixture = installation().await;
        let issuer = Issuer::start(fixture.root()).await;
        let (mut process, _connected) = linked(&fixture, &issuer).await;
        process.finish(0).await;
        Self {
            fixture,
            issuer,
            client: reqwest::Client::new(),
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.fixture.root().join(relative)
    }

    fn spawn(&self) -> Process {
        fs::remove_file(self.path("trace")).unwrap();
        self.issuer.spawn(&self.fixture)
    }

    async fn cycle(&self, expected: &str) {
        let mut process = self.spawn();
        let _connected = ready(&self.fixture.satellite, &mut process).await;
        self.status(expected).await;
        process.finish(0).await;
    }

    async fn status(&self, expected: &str) {
        let address = screen_address(&self.path("trace"), 0).await;
        let response = self
            .client
            .get(settings_runtime_url(address, "/settings/v1"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.json::<Value>().await.unwrap()["link_status"], expected);
    }

    async fn operate(&self, operation: &str, expected: &str) {
        operate(&self.client, &operator_url(&self.path("trace")), operation, expected).await;
    }

    async fn pair(&self, process: &mut Process, outcome: Value) {
        assert_pair(&self.issuer, process, &self.path("trace"), outcome).await;
    }

    async fn pair_configured_store(&self) {
        let mut process = self.spawn();
        let _connected = ready(&self.fixture.satellite, &mut process).await;
        self.pair(&mut process, json!({"outcome":"linked"})).await;
        process.finish(0).await;
    }

    fn refreshes(&self) -> Vec<u16> {
        self.issuer
            .mock
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .filter(|request| {
                request
                    .form
                    .get("grant_type")
                    .is_some_and(|kind| kind == "refresh_token")
            })
            .map(|request| request.status.unwrap())
            .collect()
    }

    fn restore_events(&self, admitted: usize, refused: usize) {
        let rows: Vec<_> = trace(&self.path("trace"))
            .into_iter()
            .filter(|row| row["item"] == "portos_grant")
            .collect();
        assert_eq!(rows.len(), admitted + refused);
        assert_eq!(
            rows.iter().filter(|row| row["event"] == "state.restored").count(),
            admitted
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row["event"] == "state.restore_failed" && row["reason"] == "not_admitted")
                .count(),
            refused
        );
        if admitted > 0 {
            let saved = trace(&self.path("trace"));
            let rotation = saved
                .iter()
                .position(|row| row["event"] == "state.saved" && row["trigger"] == "portos_rotation")
                .unwrap();
            let restore = saved.iter().position(|row| row == &rows[0]).unwrap();
            assert!(rotation < restore);
        }
    }

    fn token_path(&self) -> String {
        let issuer = &self.issuer.mock;
        let token_path = metadata(&issuer.base)["token_endpoint"].as_str().unwrap().to_owned();
        token_path.strip_prefix(&issuer.base).unwrap().to_owned()
    }

    /// Answer one operator refresh with `status` and expect its `error`.
    async fn refresh_fails(&self, status: u16, code: &str, error: &str) {
        let fault = (self.token_path(), status, json!({ "error": code }));
        let registration = self.issuer.mock.state.lock().unwrap().fault.replace(fault);
        let response = self
            .client
            .post(operator_url(&self.path("trace")))
            .bearer_auth("synthetic-screen-pair")
            .json(&json!({"operation":"refresh"}))
            .send()
            .await
            .unwrap();
        self.issuer.mock.state.lock().unwrap().fault = registration;
        assert_eq!(response.status(), reqwest::StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(response.json::<Value>().await.unwrap(), json!({ "error": error }));
    }

    async fn restore(&self, before_summary: &str, items: &str) {
        self.fixture
            .invoke(RESTORE, 0, &format!("{before_summary}restored: {items}\n"), "")
            .await;
    }
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_upgrades_legacy_and_admits_offline_and_automatic_restore() {
    let journey = Journey::paired().await;
    let legacy = legacy_record(&journey.path(LIVE));
    fs::write(journey.path(LIVE), &legacy).unwrap();
    fs::remove_file(journey.path(COPY)).unwrap();
    fs::remove_file(journey.path(GUARD)).unwrap();
    let mut process = journey.spawn();
    let connected = ready(&journey.fixture.satellite, &mut process).await;
    journey.status("linked").await;
    assert_eq!(journey.refreshes().len(), 0);
    assert!(
        fs::read(journey.path(COPY)).unwrap() == legacy,
        "Ready copy differs from live"
    );
    assert_eq!(
        trace(&journey.path("trace"))
            .iter()
            .filter(|row| row["event"] == "state.saved"
                && row["trigger"] == "ready"
                && row["items"] == json!(["portos_grant"]))
            .count(),
        1
    );
    assert!(!journey.path(GUARD).exists());
    journey.operate("refresh", "refreshed").await;
    copied(journey.fixture.root(), 0);
    process.finish(0).await;
    drop(connected);
    fs::remove_file(journey.path(LIVE)).unwrap();
    journey.restore("", ALL_ITEMS).await;
    assert_eq!(journey.refreshes(), [200]);
    journey.cycle("linked").await;
    journey.restore_events(1, 0);
    copied(journey.fixture.root(), 1);
    assert_eq!(journey.refreshes(), [200, 200]);
    fs::write(journey.path(LIVE), b"damaged grant").unwrap();
    journey.cycle("linked").await;
    journey.restore_events(1, 0);
    copied(journey.fixture.root(), 2);
    assert_eq!(journey.refreshes(), [200, 200, 200]);
    writeln!(
        std::io::stdout().lock(),
        "legacy link retained; offline and automatic restores each admitted once"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_untracked_backup_requires_link() {
    let journey = Journey::paired().await;
    let legacy = legacy_record(&journey.path(COPY));
    fs::write(journey.path(COPY), legacy).unwrap();
    fs::remove_file(journey.path(GUARD)).unwrap();
    fs::remove_file(journey.path(LIVE)).unwrap();
    journey
        .restore("portos_grant: skipped (freshness unverified)\n", OTHER_ITEMS)
        .await;
    journey.cycle("link_required").await;
    journey.restore_events(0, 0);
    assert_eq!(journey.refreshes().len(), 0);
    assert!(!journey.path(LIVE).exists());
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_refuses_changed_staged_bytes() {
    let journey = Journey::paired().await;
    fs::remove_file(journey.path(LIVE)).unwrap();
    journey.restore("", ALL_ITEMS).await;
    let mut record = fs::read(journey.path(LIVE)).unwrap();
    record.push(b'\n');
    fs::write(journey.path(LIVE), record).unwrap();
    journey.cycle("link_required").await;
    journey.restore_events(0, 0);
    assert_eq!(journey.refreshes().len(), 0);
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_refuses_once_then_repairs_by_fresh_pairing() {
    let journey = Journey::paired().await;
    let old = fs::read(journey.path(COPY)).unwrap();
    fs::remove_file(journey.path(LIVE)).unwrap();
    journey.issuer.mock.state.lock().unwrap().revoked = true;
    journey.cycle("link_required").await;
    journey.restore_events(0, 1);
    assert_eq!(journey.refreshes(), [400]);
    let unlinked = fs::read(journey.path(LIVE)).unwrap();
    assert!(!echo_mcp_auth::GrantRecord::read(&unlinked).unwrap().linked);
    assert!(!journey.path(COPY).exists(), "the refused copy stayed");
    journey.restore("", OTHER_ITEMS).await;
    for _ in 0..3 {
        journey.cycle("link_required").await;
        journey.restore_events(0, 0);
        assert_eq!(journey.refreshes(), [400]);
        assert!(fs::read(journey.path(LIVE)).unwrap() == unlinked, "live null changed");
    }
    assert_relinked(&journey).await;
    let new = fs::read(journey.path(LIVE)).unwrap();
    fs::write(journey.path(COPY), old).unwrap();
    journey
        .restore("portos_grant: skipped (older than live)\n", OTHER_ITEMS)
        .await;
    assert!(
        fs::read(journey.path(LIVE)).unwrap() == new,
        "stale restore changed the new link"
    );
    writeln!(
        std::io::stdout().lock(),
        "issuer refusals=1; three restarts: restores=0 replays=0; fresh pairing and rotation committed"
    )
    .unwrap();
}

async fn assert_relinked(journey: &Journey) {
    let mut process = journey.spawn();
    let _connected = ready(&journey.fixture.satellite, &mut process).await;
    journey.pair(&mut process, json!({"outcome":"linked"})).await;
    journey.status("linked").await;
    copied(journey.fixture.root(), 1);
    journey.operate("refresh", "refreshed").await;
    copied(journey.fixture.root(), 2);
    assert_eq!(journey.refreshes(), [400, 200]);
    process.finish(0).await;
    journey.restore_events(0, 0);
}

/// The issuer consumed the restored refresh but the process died before the
/// answer reached it. Nothing on disk tells that apart from a request that never
/// arrived, so the next start asks once more; the issuer refuses the spent
/// refresh and only that requires link. No later start asks again.
#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_asks_again_after_process_loss_until_the_issuer_refuses() {
    let journey = Journey::paired().await;
    let issuer = &journey.issuer.mock;
    issuer.state.lock().unwrap().hold = Some(journey.token_path());
    fs::remove_file(journey.path(LIVE)).unwrap();
    let mut process = journey.spawn();
    let connected = connect_satellite(&journey.fixture.satellite).await;
    tokio::time::timeout(STAGE_LIVENESS, async {
        while !issuer.state.lock().unwrap().held {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("issuer never consumed recovery grant");
    assert_eq!(journey.refreshes(), [200]);
    let attempted = fs::read(journey.path(GUARD)).unwrap();
    let write_ahead = fs::read(journey.path(LIVE)).unwrap();
    assert!(!echo_mcp_auth::GrantRecord::read(&write_ahead).unwrap().linked);
    process.child.kill().await.unwrap();
    drop(connected);
    issuer.state.lock().unwrap().hold = None;
    issuer.release.notify_one();

    journey.cycle("link_required").await;
    journey.restore_events(0, 1);
    assert_eq!(journey.refreshes(), [200, 400]);
    let refused = fs::read(journey.path(LIVE)).unwrap();
    assert!(!echo_mcp_auth::GrantRecord::read(&refused).unwrap().linked);
    journey.cycle("link_required").await;
    journey.restore_events(0, 0);
    assert_eq!(journey.refreshes(), [200, 400]);
    assert!(fs::read(journey.path(LIVE)).unwrap() == refused, "live null changed");
    assert_newer_live_wins(&journey, attempted).await;
    writeln!(
        std::io::stdout().lock(),
        "issuer consumed 1 grant before process exit; the next start asked once, the refusal required link, then 0 replays"
    )
    .unwrap();
}

/// The device regression: a rotation commits, the next refresh meets a status
/// that is not `invalid_grant`, and the process ends. The restart confirms the
/// committed copy with one refresh. A refresh that met a server error keeps the
/// grant, which serves across a restart without any refresh.
#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_survives_refreshes_the_issuer_did_not_refuse() {
    let journey = Journey::paired().await;
    let mut process = journey.spawn();
    let connected = ready(&journey.fixture.satellite, &mut process).await;
    journey.operate("refresh", "refreshed").await;
    copied(journey.fixture.root(), 1);
    journey.refresh_fails(401, "invalid_client", "transport").await;
    process.finish(0).await;
    drop(connected);
    let write_ahead = fs::read(journey.path(LIVE)).unwrap();
    assert!(!echo_mcp_auth::GrantRecord::read(&write_ahead).unwrap().linked);
    journey.cycle("linked").await;
    journey.restore_events(1, 0);
    assert_eq!(journey.refreshes(), [200, 401, 200]);
    let restored = copied(journey.fixture.root(), 2);

    let mut process = journey.spawn();
    let connected = ready(&journey.fixture.satellite, &mut process).await;
    journey.refresh_fails(503, "server_error", "transport").await;
    process.finish(0).await;
    drop(connected);
    assert!(fs::read(journey.path(LIVE)).unwrap() == restored, "kept grant changed");
    journey.cycle("linked").await;
    journey.restore_events(0, 0);
    assert_eq!(journey.refreshes(), [200, 401, 200, 503]);
    writeln!(
        std::io::stdout().lock(),
        "401 after a rotation: restart restored with 1 refresh; 503: grant kept, 0 refreshes at restart"
    )
    .unwrap();
}

async fn assert_newer_live_wins(journey: &Journey, attempted: Vec<u8>) {
    let mut process = journey.spawn();
    let connected = ready(&journey.fixture.satellite, &mut process).await;
    journey.pair(&mut process, json!({"outcome":"linked"})).await;
    let committed = copied(journey.fixture.root(), 1);
    process.finish(0).await;
    drop(connected);
    // Model a newer live commit made durable before its backup guard was published.
    fs::write(journey.path(GUARD), attempted).unwrap();
    journey.cycle("linked").await;
    journey.restore_events(0, 0);
    assert!(
        fs::read(journey.path(LIVE)).unwrap() == committed,
        "newer grant changed"
    );
    assert_eq!(journey.refreshes(), [200, 400]);
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_guard_is_scoped_to_its_original_store() {
    let journey = Journey::paired().await;
    let live = fs::read(journey.path(LIVE)).unwrap();
    let guard_path = journey.path(GUARD);
    let scope_path = journey.path(GUARD_SCOPE);
    let original_scope = fs::read(&scope_path).unwrap();
    let mut blocked: Value = serde_json::from_slice(&fs::read(&guard_path).unwrap()).unwrap();
    blocked["state"] = json!("blocked");
    blocked["grant_sha256"] = Value::Null;
    let blocked = serde_json::to_vec(&blocked).unwrap();
    fs::write(&guard_path, &blocked).unwrap();

    let config_path = journey.path("bridge.toml");
    let config = fs::read_to_string(&config_path).unwrap();
    let alternate = journey.path("portos-other");
    fs::write(
        &config_path,
        config.replace(
            &format!("state_dir='{}'", journey.path("portos").display()),
            &format!("state_dir='{}'", alternate.display()),
        ),
    )
    .unwrap();
    journey.pair_configured_store().await;
    let other_guard = fs::read(&guard_path).unwrap();
    let other_scope = fs::read(&scope_path).unwrap();
    let other_path = alternate.join("grant.json");
    let other_live = fs::read(&other_path).unwrap();
    assert_eq!(
        echo_mcp_auth::GrantRecord::read(&other_live).unwrap().generation,
        Some(0)
    );
    fs::write(&guard_path, blocked).unwrap();
    fs::write(&scope_path, original_scope).unwrap();
    journey.cycle("linked").await;
    assert!(
        fs::read(other_path).unwrap() == other_live,
        "an unrelated guard changed the live grant"
    );
    journey.restore_events(0, 0);

    fs::write(&guard_path, other_guard).unwrap();
    fs::write(&scope_path, other_scope).unwrap();
    fs::write(&config_path, config).unwrap();
    assert!(
        fs::read(journey.path(LIVE)).unwrap() == live,
        "switching stores changed the fenced grant"
    );
    journey.cycle("linked").await;
    journey.restore_events(0, 0);
    assert!(
        fs::read(journey.path(LIVE)).unwrap() == live,
        "a fence alone changed the linked grant"
    );
    assert_eq!(journey.refreshes().len(), 0);
    writeln!(
        std::io::stdout().lock(),
        "independent generation 0 remained linked; the original fence alone kept its linked grant, zero replays"
    )
    .unwrap();
}

#[tokio::test]
#[ignore = "T3 requires prebuilt embedded echo-bridge, Python and OpenSSL"]
async fn t3_portos_grant_restart_pairing_fence_failure_keeps_live_admission() {
    let journey = Journey::paired().await;
    let original = fs::read(journey.path(LIVE)).unwrap();
    let mut process = journey.spawn();
    let _connected = ready(&journey.fixture.satellite, &mut process).await;
    let obstruction = journey
        .path(GUARD)
        .with_file_name(format!(".portos-freshness.json.tmp-{}", process.child.id().unwrap()));
    fs::write(obstruction, b"injected collision").unwrap();
    journey.pair(&mut process, json!({"error":"storage"})).await;
    journey.status("linked").await;
    assert!(
        fs::read(journey.path(LIVE)).unwrap() == original,
        "failed re-pair replaced the admitted grant"
    );
    assert_eq!(journey.refreshes().len(), 0);
    assert_eq!(
        trace(&journey.path("trace"))
            .iter()
            .filter(|row| row["event"] == "mcp.link.approved")
            .count(),
        0
    );
    process.finish(0).await;
    writeln!(
        std::io::stdout().lock(),
        "pairing fence failure returned storage, kept the live grant linked and published zero approvals"
    )
    .unwrap();
}
