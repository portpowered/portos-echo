//! T3: the Settings connections over real loopback HTTP, on the saved list the
//! voice tools use. A typed key asks for the settled restart.
use super::*;

const SAVED: &str = "[[connections]]\nname='docs'\nurl='https://docs.example.invalid/mcp'\nauth='key'\n"; // lint-rules: allow-literal synthetic connection, never contacted

#[tokio::test]
async fn t3_settings_connection_key_applies_at_the_settled_restart_and_is_never_echoed() {
    let (mut fixture, owner, _send) = Fixture::open(SAVED).await;
    let trace = fixture.root.path().join("trace");
    let owner = owner.with_trace(crate::bridge_trace::Trace::open(&trace, "connections").unwrap());
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let journey = async {
        let route = |path: &str| fixture.url(&format!("/settings/v2/connections{path}"));
        let send = async |request: reqwest::RequestBuilder| {
            let response = request.send().await.unwrap();
            let status = response.status();
            (status, response.json::<Value>().await.unwrap())
        };
        let (status, list) = send(fixture.client.get(route(""))).await;
        assert_eq!(status, StatusCode::OK);
        let docs = &list["connections"][0];
        assert_eq!((&docs["name"], &docs["status"]), (&json!("docs"), &json!("needs_key")));

        let put = |path: &str, key: &str| {
            let body = json!({"version": 2, "key": key});
            fixture.client.put(route(path)).json(&body)
        };
        let (status, _) = send(put("/absent/key", "SYNTHETIC_VALUE")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, list) = send(put("/docs/key", "SYNTHETIC_VALUE")).await;
        assert_eq!(status, StatusCode::OK);
        let docs = &list["connections"][0];
        assert_eq!((&docs["status"], &docs["key_set"]), (&json!("pending"), &json!(true)));
        assert!(!list.to_string().contains("SYNTHETIC_VALUE"));
        stop.send(()).unwrap();
    };
    let ((released, completion), ()) = tokio::join!(
        owner.scope(
            async {
                crate::bridge_settings::settings_restart::requested().await;
                stopping.await.unwrap();
                "released"
            },
            || LinkStatusV1::Unconfigured
        ),
        journey
    );
    assert_eq!(released, "released");
    assert!(completion.restart_requested);
    let key = fixture.root.path().join("home/connections/docs.key");
    assert_eq!(fs::read(key).unwrap(), b"SYNTHETIC_VALUE\n");
    let recorded = fs::read_to_string(&trace).unwrap();
    assert!(recorded.contains("\"event\":\"settings.reexec_pending\""));
    assert!(recorded.contains("\"event\":\"connection.key\""));
    assert!(!recorded.contains("SYNTHETIC_VALUE") && !fixture.overlay().contains("SYNTHETIC_VALUE"));
    fixture.server.shutdown().await.unwrap();
}
