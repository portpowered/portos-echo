use super::*;
use crate::bridge_voice::ServeNotice;
use echo_agent_api::ToolResult;
use echo_contracts::endpoint::AssistantState;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;

pub(super) fn fixture(trace: &Trace, private: &Path) -> Timers {
    fixture_at(trace, private, "2026-12-07T06:50:00Z")
}

fn fixture_at(trace: &Trace, private: &Path, at: &str) -> Timers {
    let epoch = SystemTime::from(at.parse::<Timestamp>().unwrap());
    Timers::open(
        private,
        trace,
        Limits::default(),
        TimeZone::get("Europe/London").unwrap(),
        Some((epoch, Instant::now())),
        Duration::from_mins(30),
        super::condition::Conditions::default(),
    )
}

async fn runner(timers: &Timers, name: &str, args: &Value) -> ToolResult {
    timers.runner_tool(name, args, None).await.unwrap().unwrap()
}

async fn client_output(tool: &crate::bridge_codex::ClientTool, args: Value) -> Value {
    serde_json::from_str(&tool.tool_output(args.to_string()).await).unwrap()
}

pub(crate) async fn quiet_timer_fixture(trace: &Trace, private: &Path) -> Wake {
    let timers = fixture(trace, private);
    let [timer, ..] = timers.client_tools();
    let args = json!({"label":"Tea", "in_seconds":60, "speak":false, "params":{"kind":"fixture"}});
    assert_eq!(client_output(&timer, args).await["id"], "w_1");
    drop(timers);
    let timers = fixture(trace, private);
    tokio::time::advance(Duration::from_secs(60)).await;
    timers.wake(timers.due().pop().unwrap()).unwrap()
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
        let [client, ..] = timers.client_tools();
        assert_eq!(client.spec()["name"], "set_timer");
        let voice_args = json!({"label":"Tea","in_seconds":600,"speak":false});
        let voice = client_output(&client, voice_args).await;
        assert_eq!(
            voice,
            json!({"id":"w_1","label":"Tea","due":"07:00 Mon, Europe/London","in":"10 min"}) // lint-rules: allow-literal synthetic time fixture
        );
        let runner = runner(
            &timers,
            "set_timer",
            &json!({
                "label":"Another", "at":"2026-12-07T07:00:00Z", "prompt":"Synthetic durable marker",
                "params":{"kind":"test"}
            }),
        )
        .await;
        assert!(!runner.is_error);
        assert_eq!(
            runner.content,
            json!({"id":"w_2","label":"Another","due":"07:00 Mon, Europe/London","in":"10 min"}) // lint-rules: allow-literal synthetic time fixture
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

#[tokio::test(start_paused = true)]
async fn update_wake_replaces_prompt_keeps_due() {
    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture_at(&trace, private.path(), "2026-03-06T08:00:00Z");
    let scheduled = runner(
        &timers,
        "set_schedule",
        &json!({
            "label":"Morning", "cron":"0 7 * * 1-5", "prompt":"Original private context", "max_fires":1
        }),
    )
    .await;
    assert_eq!(
        scheduled.content,
        json!({"id":"w_1","label":"Morning","next":"07:00 Mon, Europe/London","in":"2 d 23 h"}) // lint-rules: allow-literal synthetic time fixture
    );
    let update = runner(
        &timers,
        "update_wake",
        &json!({
            "id":"w_1", "label":"Updated", "prompt":"Replacement private context", "params":{"kind":"fixture"}
        }),
    )
    .await;
    assert_eq!(update.content, json!({"id":"w_1"}));
    drop(timers);
    let timers = fixture_at(&trace, private.path(), "2026-03-06T08:00:00Z");
    let list = runner(&timers, "list_wakes", &json!({})).await;
    assert_eq!(
        list.content,
        json!({"wakes":[{"id":"w_1","kind":"schedule","label":"Updated",
        "next":"07:00 Mon, Europe/London","state":"armed","armed_by":"runner"}]}) // lint-rules: allow-literal synthetic time fixture
    );
    assert_schedule_delivery(timers).await;
}

#[tokio::test(start_paused = true)]
async fn invalid_schedule_zone_leaves_armed_timer_reloadable() {
    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    let armed = runner(
        &timers,
        "set_timer",
        &json!({"label":"Tea", "in_seconds":60, "prompt":"Saved timer"}),
    )
    .await;
    let published = private.path().join("cron/wakes.json");
    let saved = std::fs::read(&published).unwrap();
    let schedule = runner(
        &timers,
        "set_schedule",
        &json!({
            "label":"Morning", "cron":"0 7 * * *", "prompt":"Invalid schedule", "tz":"Etc/Unknown",
        }),
    )
    .await;
    assert!(schedule.is_error);
    assert_eq!(
        schedule.content,
        json!({
            "error":"bad_zone", "reason":"Choose a valid time zone such as Europe/London.",
        })
    );
    assert_eq!(std::fs::read(published).unwrap(), saved);
    drop(timers);
    let timers = fixture(&trace, private.path());
    tokio::time::advance(Duration::from_secs(60)).await;
    let due = timers.due();
    assert_eq!(due.len(), 1);
    assert_eq!(json!(due[0].id.0), armed.content["id"]);
    assert_eq!(due[0].prompt, "Saved timer");
}

async fn assert_schedule_delivery(timers: Timers) {
    let voice = Voice::default();
    voice.observe(&ServeNotice::Ready).unwrap();
    let session = voice.begin_remote(AssistantState::Listening).unwrap();
    voice.remote_admitted(&session);
    let mut inbox = super::super::CallInbox::new(voice.live_wakes());
    inbox.bind(true);
    scope(Some((timers, &voice)), async {
        let deadline = Duration::from_hours(71);
        let one_second = Duration::from_secs(1);
        tokio::time::advance(deadline.saturating_sub(one_second)).await;
        assert!(inbox.take().is_none());
        tokio::time::advance(one_second).await;
        let pending = tokio::time::timeout(Duration::from_millis(50), inbox.recv())
            .await
            .unwrap();
        assert_eq!(pending.wake.origin.name(), "schedule");
        assert!(pending.wake.mode == WakeMode::InjectOrStart && pending.wake.speak);
        assert_eq!(
            super::super::wake_text(&pending.wake),
            concat!(
                "[Wake w_1 · schedule \"Updated\" · fired 07:00 · armed 08:00 by the runner]\n", // lint-rules: allow-literal synthetic time fixture
                "Replacement private context\n(set 08:00 Fri, Europe/London, label Updated)\n\n", // lint-rules: allow-literal synthetic time fixture
                "Parameters (for you, never read aloud):\n```json\n{\n  \"kind\": \"fixture\"\n}\n```"
            )
        );
        assert!(inbox.take().is_none());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn voice_wake_tools_list_and_cancel_by_id() {
    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    let [timer, list, cancel, _] = timers.client_tools();
    assert_eq!(
        [
            timer.spec()["name"].clone(),
            list.spec()["name"].clone(),
            cancel.spec()["name"].clone()
        ],
        ["set_timer", "list_wakes", "cancel_wake"].map(Value::from)
    );
    assert_eq!(client_output(&list, json!({})).await, json!({"wakes":[]}));
    assert_eq!(
        client_output(&timer, json!({"label":"Tea","in_seconds":120})).await["id"],
        "w_1"
    );
    assert_eq!(
        client_output(&list, json!({})).await,
        json!({"wakes":[{"id":"w_1","kind":"timer",
        "label":"Tea","next":"06:52 Mon, Europe/London","state":"armed","armed_by":"voice"}]}) // lint-rules: allow-literal synthetic time fixture
    );
    for cancelled in [true, false] {
        assert_eq!(
            client_output(&cancel, json!({"id":"w_1"})).await,
            json!({"id":"w_1","cancelled":cancelled})
        );
    }
    tokio::time::advance(Duration::from_secs(120)).await;
    assert!(timers.due().is_empty());
    assert_eq!(client_output(&list, json!({})).await, json!({"wakes":[]}));
}

#[tokio::test(start_paused = true)]
async fn a_denied_timer_wake_records_one_private_safe_drop() {
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    let voice = Voice::default();
    let (_lease, receiver) = watch::channel(());
    let inbox = WakeInbox::new(voice.clone(), receiver, Some(&trace));
    let marker = "Synthetic private wake marker";
    let armed = runner(
        &timers,
        "set_timer",
        &json!({"label":"Tea","in_seconds":1,"prompt":marker}),
    )
    .await;
    assert_eq!(armed.content["id"], "w_1");
    tokio::time::advance(Duration::from_secs(1)).await;
    let due = timers.due().pop().unwrap();
    let wake = timers.wake(due).unwrap();
    assert_eq!(inbox.post(wake).await, Err(super::super::WakeRefused::NotReady));
    assert!(timers.due().is_empty());
    assert!(tokio::time::timeout(Duration::ZERO, voice.next_start()).await.is_err());
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains(marker));
    let rows: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|row: &Value| row["event"] == "wake.dropped")
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["origin"], "timer");
    assert_eq!(rows[0]["reason"], "not_ready");
}

#[tokio::test(start_paused = true)]
async fn session_end_removes_only_session_entries() {
    use echo_svc_cron::{Entry, Kind};

    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    runner(&timers, "set_timer", &json!({"label":"Tea","in_seconds":120})).await;
    timers
        .change(|cron, now| {
            cron.arm(
                Entry {
                    kind: Kind::Every {
                        period: Duration::from_secs(5),
                        max_fires: None,
                        until: None,
                    },
                    scope: Scope::Session,
                    prompt: "Private poll".into(),
                    params: None,
                    label: Some("Poll".into()),
                },
                now,
            )
        })
        .unwrap();
    let before = runner(&timers, "list_wakes", &json!({})).await.content;
    assert_eq!(before["wakes"].as_array().unwrap().len(), 2);
    assert_eq!(before["wakes"][0]["id"], "w_2");
    timers.end_session();
    let after = runner(&timers, "list_wakes", &json!({})).await.content;
    assert_eq!(after, json!({"wakes":[before["wakes"][1]]}));
    assert_eq!(
        timers.world().core_deadline(),
        Some(Instant::now() + Duration::from_secs(120))
    );
}

#[tokio::test(start_paused = true)]
async fn management_refusals_arm_nothing() {
    let private = tempfile::tempdir().unwrap();
    let trace = Trace::open(&private.path().join("trace"), "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    for (name, args, code) in [
        (
            "set_schedule",
            json!({"label":"Morning","cron":"*/0 * * * *","prompt":"private"}),
            "bad_cron",
        ),
        (
            "set_schedule",
            json!({"label":"Morning","cron":"0 7 * * *","prompt":"private","tz":"Fixture/Unknown"}),
            "bad_zone",
        ),
        (
            "set_schedule",
            json!({"label":"Morning","cron":"0 7 * * *","prompt":"private","max_fires":0}),
            "bad_arguments",
        ),
        (
            "set_schedule",
            json!({"label":"Morning","cron":"0 7 * * *","prompt":"private","speak":false}),
            "bad_arguments",
        ),
        (
            "set_schedule",
            json!({"label":"Morning","cron":"0 7 * * *","prompt":"private","until":"2026-12-08T07:00:00+0000"}), // lint-rules: allow-literal synthetic time fixture
            "bad_arguments",
        ),
        ("update_wake", json!({"id":"w_7","prompt":"private"}), "bad_arguments"),
        (
            "update_wake",
            json!({"id":"w_7","params":{"fired":true}}),
            "bad_arguments",
        ),
        ("list_wakes", json!({"limit":1}), "bad_arguments"),
        ("cancel_wake", json!(["w_7"]), "bad_arguments"),
    ] {
        let result = runner(&timers, name, &args).await;
        assert!(result.is_error);
        assert_eq!(result.content["error"], code);
        assert_eq!(result.content.as_object().unwrap().len(), 2);
        assert!(result.content["reason"].as_str().unwrap().ends_with('.'));
        assert!(!result.content.to_string().contains("private"));
    }
    assert_eq!(
        runner(&timers, "list_wakes", &json!({})).await.content,
        json!({"wakes":[]})
    );
    assert!(!private.path().join("cron/wakes.json").exists());
}

#[test]
fn refusal_has_code_and_reason() {
    for (code, reason) in [
        ("too_many", "There are already too many wakes armed."),
        ("period_too_short", "Use a longer period."),
        ("in_past", "There is no future time in that range."),
        ("bad_cron", "Use five valid cron fields."),
        ("bad_zone", "Choose a valid time zone such as Europe/London."),
        ("outside_roots", "Choose a path under the workspace or media directory."),
        ("no_session", "Start a voice session before arming a loop."),
        ("unavailable", "Timers and calendar schedules are available here."),
        ("bad_arguments", "Check the wake arguments and try again."),
    ] {
        let result = super::timer_tool::refusal(code, reason);
        assert!(result.is_error);
        assert_eq!(result.content, json!({"error":code,"reason":reason}));
    }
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
    let [voice, runner] = deliveries.as_slice() else {
        unreachable!()
    };
    assert_eq!(
        voice.wake.text,
        "[Wake w_1 · timer \"Tea\" · fired 07:00 · armed 06:50 by the voice]\nTimer \"Tea\" is done.\n(set 06:50 Mon, Europe/London, label Tea)" // lint-rules: allow-literal synthetic time fixture
    );
    assert!(!voice.wake.speak);
    assert_eq!(
        runner.wake.text,
        "[Wake w_2 · timer \"Another\" · fired 07:00 · armed 06:50 by the runner]\nSynthetic durable marker\n(set 06:50 Mon, Europe/London, label Another)" // lint-rules: allow-literal synthetic time fixture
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
    let accepted = runner(
        &timers,
        "set_timer",
        &json!({"label":"Tea","in_seconds":60,"params":{"x":"a".repeat(8184)}}),
    )
    .await;
    assert_eq!(
        accepted.content,
        json!({"id":"w_1","label":"Tea","due":"06:51 Mon, Europe/London","in":"1 min"}) // lint-rules: allow-literal synthetic time fixture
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
        let refused = runner(&timers, "set_timer", &input).await;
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

#[tokio::test(start_paused = true)]
async fn restart_traces_only_missed_wake_metadata() {
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("trace");
    let trace = Trace::open(&path, "api_key").unwrap();
    let timers = fixture(&trace, private.path());
    assert_eq!(
        runner(
            &timers,
            "set_timer",
            &json!({
                "label":"Private label", "prompt":"Private prompt", "params":{"kind":"private fact"}, "in_seconds":60,
            })
        )
        .await
        .content["id"],
        "w_1"
    );
    drop(timers);

    let restarted_at = "2026-12-07T06:56:01Z";
    let timers = fixture_at(&trace, private.path(), restarted_at);
    assert_eq!(timers.due().len(), 0);
    assert_eq!(timers.due().len(), 0);
    let rows = std::fs::read_to_string(path).unwrap();
    let missed: Vec<_> = rows
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).unwrap())
        .filter(|row| row["event"] == "wake.missed")
        .collect();
    assert_eq!(
        missed,
        [json!({"event":"wake.missed", "elapsed_ms":0,
        "provider_auth_mode":"api_key", "id":"w_1", "origin":"timer", "late_seconds":301})]
    );
}
