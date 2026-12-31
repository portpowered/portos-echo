//! T3: the voice-model Settings over real loopback HTTP. A save writes the
//! sparse `[live]` and `[vision]` leaves, then requests the settled restart.
use super::*;

async fn patch_v2(fixture: &Fixture, live: Value) -> (StatusCode, Value) {
    let response = fixture
        .client
        .patch(fixture.url("/settings/v2"))
        .json(&json!({"version":2, "settings":{"live":live}}))
        .send()
        .await
        .unwrap();
    (response.status(), response.json().await.unwrap())
}

async fn live_values(fixture: &Fixture) -> Value {
    let response = fixture.client.get(fixture.url("/settings/v2")).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json::<Value>().await.unwrap()["settings"]["live"].clone()
}

#[tokio::test]
async fn t3_settings_voice_model_save_writes_live_leaves_and_requests_restart() {
    let (mut fixture, owner, _) = Fixture::open("").await;
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let journey = async {
        assert_eq!(
            live_values(&fixture).await,
            json!({"protocol":"live","live_voice":"marin","speech_eagerness":"medium",
                "realtime_model":"gpt-realtime-2.1","realtime_voice":"marin",
                "realtime_effort":"minimal","vision_stream":false})
        );
        // The base file's validation refuses the save, without the value, and writes nothing.
        let (status, body) = patch_v2(&fixture, json!({"realtime_voice":"SYNTHETIC"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body,
            json!({"version":2,"message":"live.realtime_voice: expected a realtime voice name"})
        );
        assert_eq!(fixture.overlay(), "");
        let (status, body) = patch_v2(&fixture, json!({"realtime_effort":"SYNTHETIC"})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body,
            json!({"version":2,"message":"live.realtime_effort: expected minimal, low, medium, high or xhigh"})
        );
        assert_eq!(fixture.overlay(), "");
        let (status, body) = patch_v2(
            &fixture,
            json!({"protocol":"realtime","realtime_effort":"low","vision_stream":true}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, json!({"version":2,"restart_pending":true}));
        assert_eq!(
            fixture.overlay(),
            "[live]\nprotocol = \"realtime\"\nrealtime_effort = \"low\"\n\n[vision]\nstream = true\n"
        );
        assert_eq!(
            live_values(&fixture).await,
            json!({"protocol":"realtime","live_voice":"marin","speech_eagerness":"medium",
                "realtime_model":"gpt-realtime-2.1","realtime_voice":"marin",
                "realtime_effort":"low","vision_stream":true})
        );
        stop.send(()).unwrap();
    };
    let ((released, completion), ()) = tokio::join!(
        owner.scope(
            async {
                // The voice generation stops at its settled boundary, then re-execs.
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
    fixture.server.shutdown().await.unwrap();
}
