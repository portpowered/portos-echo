use super::*;

#[tokio::test(start_paused = true)]
async fn idle_start_forwards_context_to_live_history() {
    tokio::task::LocalSet::new()
        .run_until(Box::pin(bridge_mcp::bridge_component::drive(async {
            let home = tempfile::tempdir().unwrap();
            let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
            mock.enable_endpoint_audience().unwrap();
            let mut grant = registered(&mock, home.path()).await;
            let mut gateway = Gateway::open(&mock).await;
            let mut fixture = fixture(home.path(), &mock, &gateway, grant.grant.clone()).await;
            fixture.settings.save(true, "Hall Echo").await;
            gateway.assert_upgrade(CLAIMED).await;
            send(
                &gateway,
                &command(
                    "start-session",
                    "wake-context",
                    DEVICE,
                    &json!({"reason":"fixture","initialText":"Wake marker","listen":false,
                            "context":{"kind":"synthetic alarm"}}),
                ),
            )
            .await;
            let start = app_open(&mut fixture.app, Duration::ZERO, true).await;
            let expected = "Wake marker\n\nParameters (for you, never read aloud):\n```json\n{\n  \"kind\": \"synthetic alarm\"\n}\n```";
            assert_eq!(start["params"]["initialItems"][1], json!({"role":"user","text":expected}));
            let reply = outcome(&mock, "wake-context").await["startSession"].clone();
            assert_eq!(reply["delivery"], "STARTED");
            assert_eq!(reply["state"], "THINKING");
            play_reply(&mut fixture.app, &mut fixture.device, "Wake marker").await;
            app_stop(&mut fixture.app).await;
            assert_end(&mock, reply["sessionId"].as_str().unwrap(), "REMOTE", "COMPLETED").await;
            assert_eq!(receipts(&mock).len(), 1);
            fixture.settings.close().await;
            gateway.assert_disconnect().await;
            grant.close().await;
        })))
        .await;
}
