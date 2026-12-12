//! T3: Settings reports, probes and unpairs the in-process link against the loopback fake.
use super::*;
use crate::bridge_muse::{Muse, PAIRING};
use echo_svc_muse::{fake::FakeMuse, import_pairing};
use std::sync::Arc;

#[tokio::test]
async fn t3_settings_muse_reports_probes_refuses_connection_fields_and_unpairs() {
    let (mut fixture, owner, _) = Fixture::open("[agent]\ndaily_request_cap=8\n").await;
    let fake = FakeMuse::start().await.unwrap();
    let state = fixture.root.path().join("home/muse");
    let completion = unpaired(&fixture, owner, &fake, &state).await;
    import_pairing(&state.join(PAIRING), &fake.upstream_pairing()).unwrap();
    let muse = Arc::new(Muse::start(&state, Some(fake.roots_pem()), None));
    let owner = fixture.remount(completion.host).await.with_muse(Some(muse.clone()));
    let before = fixture.overlay();
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let journey = async {
        probe(&fixture, json!({"version":2,"reachable":true})).await;
        assert_eq!(
            snapshot(&fixture, true).await["muse"],
            json!({"configured":true,"reachability":"reachable"})
        );
        for refused in [
            json!({"url":"https://127.0.0.1:1"}),
            json!({"credential":"SYNTHETIC_VALUE"}),
        ] {
            let response = patch(&fixture, refused).await;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let body = response.text().await.unwrap();
            assert!(body.contains("echo-bridge import-muse"));
            assert!(!body.contains("SYNTHETIC_VALUE"));
        }
        assert_eq!(fixture.overlay(), before);
        let cleared = patch(&fixture, json!({"clear":true})).await;
        assert_eq!(cleared.status(), StatusCode::OK);
        assert_eq!(cleared.json::<Value>().await.unwrap()["restart_pending"], false);
        assert_eq!(
            snapshot(&fixture, true).await["muse"],
            json!({"configured":false,"reachability":"unchecked"})
        );
        probe(&fixture, json!({"version":2,"reachable":false,"reason":"unconfigured"})).await;
        stop.send(()).unwrap();
    };
    let (((), completion), ()) = tokio::join!(
        owner.scope(async { stopping.await.unwrap() }, || LinkStatusV1::Unconfigured),
        journey
    );
    assert!(!completion.restart_requested);
    muse.stop().await.unwrap();
    assert!(!state.join(PAIRING).exists());
    assert_eq!(fixture.overlay(), before);
    fixture.server.shutdown().await.unwrap();
}

#[tokio::test]
async fn t3_settings_muse_probe_reports_an_unavailable_peer() {
    let (mut fixture, owner, _) = Fixture::open("").await;
    let fake = FakeMuse::start().await.unwrap();
    let state = fixture.root.path().join("home/muse");
    crate::bridge_private::directory(&state).unwrap();
    import_pairing(&state.join(PAIRING), &fake.upstream_pairing()).unwrap();
    let roots = fake.roots_pem().to_vec();
    drop(fake);
    // Let the aborted listeners close before the link dials.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let muse = Arc::new(Muse::start(&state, Some(&roots), None));
    let owner = owner.with_muse(Some(muse.clone()));
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let journey = async {
        probe(&fixture, json!({"version":2,"reachable":false,"reason":"unavailable"})).await;
        // The link may already be retrying, which reads as unchecked.
        let status = snapshot(&fixture, true).await["muse"].clone();
        assert_eq!(status["configured"], true);
        assert!(
            status == json!({"configured":true,"reachability":"unreachable","reason":"unavailable"})
                || status == json!({"configured":true,"reachability":"unchecked"}),
            "{status}"
        );
        stop.send(()).unwrap();
    };
    let (((), _), ()) = tokio::join!(
        owner.scope(async { stopping.await.unwrap() }, || LinkStatusV1::Unconfigured),
        journey
    );
    muse.stop().await.unwrap();
    assert!(state.join(PAIRING).exists());
    fixture.server.shutdown().await.unwrap();
}

/// Before any import the link is configured but unpaired, and probes are guarded.
async fn unpaired(
    fixture: &Fixture,
    owner: SettingsService,
    fake: &FakeMuse,
    state: &std::path::Path,
) -> SettingsCompletion {
    let muse = Arc::new(Muse::start(state, Some(fake.roots_pem()), None));
    let owner = owner.with_muse(Some(muse.clone()));
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let journey = async {
        assert!(snapshot(fixture, false).await.get("muse").is_none());
        assert_eq!(
            snapshot(fixture, true).await["muse"],
            json!({"configured":false,"reachability":"unchecked"})
        );
        probe(fixture, json!({"version":2,"reachable":false,"reason":"unconfigured"})).await;
        guard_probes(fixture).await;
        stop.send(()).unwrap();
    };
    let (((), completion), ()) = tokio::join!(
        owner.scope(async { stopping.await.unwrap() }, || LinkStatusV1::Unconfigured),
        journey
    );
    muse.stop().await.unwrap();
    completion
}

async fn patch(fixture: &Fixture, muse: Value) -> reqwest::Response {
    fixture
        .client
        .patch(fixture.url("/settings/v2"))
        .json(&json!({
            "version":2,"settings":{"muse":muse}
        }))
        .send()
        .await
        .unwrap()
}

async fn guard_probes(fixture: &Fixture) {
    let route = fixture.url("/settings/v2/muse");
    let valid = json!({"version":2,"operation":"probe"});
    for (request, status) in [
        (
            fixture.client.post(route.replace(TOKEN, "wrong")).body("invalid"),
            StatusCode::UNAUTHORIZED,
        ),
        (
            fixture
                .client
                .post(&route)
                .header("origin", "http://127.0.0.1:1")
                .json(&valid),
            StatusCode::FORBIDDEN,
        ),
        (
            fixture.client.post(&route).body("{}"),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ),
        (
            fixture
                .client
                .post(&route)
                .json(&json!({"version":1,"operation":"probe"})),
            StatusCode::BAD_REQUEST,
        ),
        (
            fixture
                .client
                .post(&route)
                .json(&json!({"version":2,"operation":"probe","extra":"x".repeat(1024)})),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let refused = request.send().await.unwrap();
        assert_eq!(refused.status(), status);
        assert_eq!(refused.bytes().await.unwrap().as_ref(), b"");
    }
}

async fn snapshot(fixture: &Fixture, muse: bool) -> Value {
    let response = fixture
        .client
        .get(fixture.url("/settings/v2"))
        .query(&[("include_muse", muse)])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    response.json().await.unwrap()
}

async fn probe(fixture: &Fixture, expected: Value) {
    let response = fixture
        .client
        .post(fixture.url("/settings/v2/muse"))
        .json(&json!({"version":2,"operation":"probe"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.json::<Value>().await.unwrap(), expected);
}
