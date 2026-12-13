use super::*;

#[tokio::test(start_paused = true)]
async fn start_session_while_live_is_delivered() {
    live_start(
        json!({"reason":"fixture","initialText":"Wake marker","whenActive":"DELIVER"}),
        true,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn start_session_while_live_refuse_keeps_busy() {
    live_start(
        json!({"reason":"fixture","initialText":"Wake marker","whenActive":"REFUSE"}),
        false,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn start_session_without_text_while_live_is_busy() {
    live_start(json!({"reason":"fixture"}), false).await;
}

async fn live_start(payload: Value, delivered: bool) {
    tokio::task::LocalSet::new()
        .run_until(Box::pin(bridge_mcp::drive(async {
            let home = tempfile::tempdir().unwrap();
            let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
            mock.enable_endpoint_audience().unwrap();
            let mut grant = registered(&mock, home.path()).await;
            let mut gateway = Gateway::open(&mock).await;
            let mut fixture = fixture(home.path(), &mock, &gateway, grant.grant.clone()).await;
            fixture.settings.save(true, "Hall Echo").await;
            gateway.assert_upgrade(CLAIMED).await;
            let first = begin_text(
                &gateway,
                &mock,
                &mut fixture.app,
                ("first", false, "first reply"),
                Duration::ZERO,
            )
            .await;
            let session = first["sessionId"].as_str().unwrap();
            send(&gateway, &command("start-session", "live", DEVICE, &payload)).await;
            let reply = outcome(&mock, "live").await;
            if delivered {
                assert_eq!(reply["startSession"]["delivery"], "DELIVERED", "{reply}");
                assert_eq!(reply["startSession"]["sessionId"], session);
            } else {
                assert_eq!(
                    reply,
                    json!({"error":{"code":"BUSY","sessionId":session,"origin":"REMOTE"}})
                );
                let raw = receipts(&mock)
                    .into_iter()
                    .find(|receipt| receipt.correlation_token() == Some("live"))
                    .unwrap()
                    .json
                    .unwrap();
                assert_eq!(raw["header"]["name"], "error-dispatch");
                assert_eq!(raw["payload"]["error"]["type"], "ENDPOINT_BUSY");
            }
            play_reply(&mut fixture.app, &mut fixture.device, "first reply").await;
            if delivered {
                assert_live_append(&mut fixture.app).await;
                play_reply(&mut fixture.app, &mut fixture.device, "Wake marker").await;
            }
            app_stop(&mut fixture.app).await;
            assert_end(&mock, session, "REMOTE", "COMPLETED").await;
            fixture.settings.close().await;
            gateway.assert_disconnect().await;
            grant.close().await;
            assert_eq!(
                receipts(&mock)
                    .iter()
                    .filter(|reply| reply.correlation_token() == Some("live"))
                    .count(),
                1
            );
        })))
        .await;
}

async fn assert_live_append(app: &mut BufReader<DuplexStream>) {
    let item = rpc(app, "thread/realtime/appendText").await;
    assert_eq!(
        item["params"],
        json!({"threadId":"test-thread","role":"user","text":"Wake marker"})
    );
    answer(app, &item, json!({})).await;
    let speech = rpc(app, "thread/realtime/appendSpeech").await;
    assert_eq!(speech["params"], json!({"threadId":"test-thread","text":"Wake marker"}));
    answer(app, &speech, json!({})).await;
}

#[tokio::test(start_paused = true)]
async fn idle_start_forwards_context_to_live_history() {
    tokio::task::LocalSet::new()
        .run_until(Box::pin(bridge_mcp::drive(async {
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
            voice_asked(&mut fixture.app).await;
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

/// The text start's voice is asked to speak the agent's answer as its media
/// connects.
pub(super) async fn voice_asked(app: &mut BufReader<DuplexStream>) {
    let speech = rpc(app, "thread/realtime/appendSpeech").await;
    let asked = speech["params"]["text"].as_str().unwrap();
    assert!(
        asked.starts_with("The agent has already done the user's typed request above."),
        "{asked}"
    );
    answer(app, &speech, json!({})).await;
}
