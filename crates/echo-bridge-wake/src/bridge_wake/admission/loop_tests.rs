use super::*;
use crate::bridge_wake::{
    CallInbox,
    cron::{poll_loop_fixture, with_loop_fixture},
};
use serde_json::{Value, json};
use tokio::time::advance;

#[tokio::test(start_paused = true)]
async fn session_end_stops_loops() {
    for explicit in [true, false] {
        let stops = with_loop_fixture(async |_, timers, voice, run, inbox| {
            let id = voice.state.borrow().active.as_ref().unwrap().id.clone();
            let call = async |name, args| {
                timers
                    .runner_tool(name, &args, Some(run.token()))
                    .await
                    .unwrap()
                    .unwrap()
                    .content
            };
            let timer = call("set_timer", json!({"label":"Durable fixture","in_seconds":120})).await;
            for id in ["w_2", "w_3"] {
                let result = call(
                    "start_loop",
                    json!({"label":"Fixture","every_seconds":15,"prompt":"Tick"}),
                )
                .await;
                assert_eq!(result["id"], id);
            }
            advance(Duration::from_secs(15)).await;
            assert_eq!(poll_loop_fixture(&timers, &voice), 0);
            assert!(inbox.pending());
            assert_eq!(voice.end("stale", Instant::now()).await.code(), "NOT_FOUND");
            if explicit {
                let received = Instant::now();
                let (reply, ()) = tokio::join!(voice.end(&id, received), async {
                    voice.ending().await;
                    assert_eq!(poll_loop_fixture(&timers, &voice), 0);
                    assert!(!inbox.pending());
                    voice.close_finished();
                });
                assert_eq!(reply.code(), "OK");
            } else {
                voice.close_finished();
            }
            drop(run);
            drop(inbox);
            advance(Duration::from_secs(10)).await;
            assert_eq!(poll_loop_fixture(&timers, &voice), 0);
            let replacement = CallInbox::new(voice.live_wakes());
            assert!(replacement.take().is_none());
            let listed: Value = timers
                .runner_tool("list_wakes", &json!({}), None)
                .await
                .unwrap()
                .unwrap()
                .content;
            assert_eq!(listed["wakes"].as_array().unwrap().len(), 1);
            assert_eq!(listed["wakes"][0]["id"], timer["id"]);
        })
        .await
        .unwrap();
        let reason = if explicit { "portos" } else { "session" };
        assert_eq!(stops, [("w_2".into(), reason.into()), ("w_3".into(), reason.into())]);
    }
}
