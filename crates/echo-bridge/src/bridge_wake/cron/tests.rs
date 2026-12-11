use super::*;
use crate::bridge_voice::ServeNotice;
use echo_contracts::endpoint::AssistantState;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

fn fixture(trace: &Trace, private: &Path) -> Timers {
    let epoch = SystemTime::from("2026-12-07T06:50:00Z".parse::<Timestamp>().unwrap());
    Timers::open(
        private,
        trace,
        Limits::default(),
        TimeZone::get("Europe/London").unwrap(),
        Some((epoch, Instant::now())),
    )
}

#[tokio::test(start_paused = true)]
async fn timer_tools_return_zoned_time_and_project_exactly_one_durable_wake_each() {
    let private = tempfile::tempdir().unwrap();
    let trace_path = private.path().join("trace");
    let trace = Trace::open(&trace_path, "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let session = voice.begin_remote(AssistantState::Listening).unwrap();
    voice.remote_admitted(&session);
    let mut inbox = super::super::CallInbox::new(voice.live_wakes());
    inbox.bind(true);
    scope(Some((timers.clone(), &voice)), async {
        let client = timers.client_tool();
        assert_eq!(client.spec()["name"], SET_TIMER);
        let voice_args = json!({"label":"Tea","in_seconds":600,"speak":false});
        let voice: Value = serde_json::from_str(&client.tool_output(voice_args.to_string()).await).unwrap();
        assert_eq!(
            voice,
            json!({"id":"w_1","label":"Tea","due":"07:00 Mon, Europe/London","in":"10 min"})
        );
        let runner = timers
            .runner_timer(json!({
                "label":"Another", "at":"2026-12-07T07:00:00Z", "prompt":"Synthetic durable marker",
                "params":{"kind":"test"}
            }))
            .unwrap();
        assert!(!runner.is_error);
        assert_eq!(
            runner.content,
            json!({"id":"w_2","label":"Another","due":"07:00 Mon, Europe/London","in":"10 min"})
        );
        assert_eq!(
            std::fs::metadata(private.path().join("cron/wakes.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        tokio::time::advance(Duration::from_secs(599)).await;
        assert!(inbox.take().is_none());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_live_deliveries(&mut inbox).await;
        assert!(
            !std::fs::read_to_string(trace_path)
                .unwrap()
                .contains("Synthetic durable marker")
        );
    })
    .await;
}

async fn assert_live_deliveries(inbox: &mut super::super::CallInbox) {
    let mut deliveries = Vec::new();
    for _ in 0..2 {
        let pending = tokio::time::timeout(Duration::from_millis(50), inbox.recv())
            .await
            .unwrap();
        assert_eq!(pending.wake.origin.name(), "timer");
        deliveries.push(pending);
    }
    assert!(inbox.take().is_none());
    deliveries.sort_by(|first, second| first.wake.text.cmp(&second.wake.text));
    let [runner, voice] = deliveries.as_slice() else {
        unreachable!()
    };
    assert_eq!(
        voice.wake.text,
        "Timer \"Tea\" is done.\n(set 06:50 Mon, Europe/London, label Tea)"
    );
    assert!(!voice.wake.speak);
    assert_eq!(
        runner.wake.text,
        "Synthetic durable marker\n(set 06:50 Mon, Europe/London, label Another)"
    );
    assert_eq!(runner.wake.params, json!({"kind":"test"}).as_object().cloned());
    assert!(runner.wake.speak);
}

#[tokio::test(start_paused = true)]
async fn timer_refusals_keep_last_good_deadline_and_file() {
    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    let path = private.path().join("cron/wakes.json");
    let accepted = timers
        .runner_timer(json!({"label":"Tea","in_seconds":60,"params":{"x":"a".repeat(8184)}}))
        .unwrap();
    assert_eq!(
        accepted.content,
        json!({"id":"w_1","label":"Tea","due":"06:51 Mon, Europe/London","in":"1 min"})
    );
    let before = std::fs::read(&path).unwrap();
    for (input, code) in [
        (json!({"label":"Tea"}), "bad_arguments"),
        (
            json!({"label":"Tea","in_seconds":1,"at":"2026-12-07T06:51:00Z"}),
            "bad_arguments",
        ),
        (
            json!({"label":"Tea","in_seconds":1,"params": {"x":"a".repeat(8185)}}),
            "bad_arguments",
        ),
        (json!({"label":"Tea","in_seconds":1,"params": [1]}), "bad_arguments"),
        (
            json!({"label":"Tea","in_seconds":1,"params": {"fired": true}}),
            "bad_arguments",
        ),
        (json!({"label":"Tea","at":"2026-12-07T06:49:59Z"}), "in_past"),
    ] {
        let refused = timers.runner_timer(input).unwrap();
        assert!(refused.is_error);
        assert_eq!(refused.content["error"], code);
        assert!(
            refused.content["reason"]
                .as_str()
                .is_some_and(|reason| reason.ends_with('.'))
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    assert_eq!(
        timers.world().core_deadline(),
        Some(Instant::now() + Duration::from_secs(60))
    );
}
