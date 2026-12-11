//! T3: the paired gateway and outbox share the production timer owner and World.
use super::*;
use crate::bridge_wake::{CallInbox, Settlement, cron};
use echo_contracts::endpoint::{
    AssistantState,
    reminders::{
        CREATE_REMINDER, CreateReminderResponse, DELETE_REMINDER, DeleteReminderResponse, LIST_REMINDERS,
        ListRemindersResponse, UPDATE_REMINDER, UpdateReminderResponse,
    },
};
use echo_svc_cron::{CronExpr, Entry, Kind, Scope, WakeId};
use jiff::tz::TimeZone;
use tokio::sync::oneshot;

#[path = "reminders/refusals.rs"]
mod refusals;

const NOW: &str = "2026-12-11T12:00:00Z";
const DUE: &str = "2026-12-11T12:10:00Z";
const LATER: &str = "2026-12-11T12:15:00Z";
const NOTES: &str = "Synthetic timer marker.";
const EDITED: &str = "Updated synthetic marker.";

struct Fixture {
    home: tempfile::TempDir,
    mock: Mock,
    grant: bridge_mcp::Runtime,
    gateway: Gateway,
}

struct Owner {
    settings: Settings,
    inbox: CallInbox,
    timers: cron::Timers,
}

impl Fixture {
    async fn open() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mock = Mock::bind_at_epoch(EPOCH).await.unwrap();
        mock.enable_endpoint_audience().unwrap();
        let grant = registered(&mock, home.path()).await;
        let gateway = Gateway::open(&mock).await;
        Self {
            home,
            mock,
            grant,
            gateway,
        }
    }

    async fn owner(&mut self) -> Owner {
        let home = self.home.path();
        let trace = Trace::open(&home.join("reminder-trace"), "api_key").unwrap();
        let timers = cron::reminders::test_timers(home, &trace, NOW.parse().unwrap());
        let owner = timers.clone();
        let grant = self.grant.grant.clone();
        let (service, settings) = Settings::configured(home, &self.mock, &self.gateway, false);
        let (ready, inbox) = oneshot::channel();
        let settings = Settings::serve_with_owner(settings, |stop| {
            tokio::spawn(async move {
                let work = async {
                    let voice = crate::bridge_endpoint::voice::Voice::current().unwrap();
                    voice.observe(&crate::bridge_voice::ServeNotice::Ready).unwrap();
                    let session = voice.begin_remote(AssistantState::Listening).unwrap();
                    voice.remote_admitted(&session);
                    let mut inbox = CallInbox::new(voice.live_wakes());
                    inbox.bind(true);
                    cron::scope(Some((owner, &voice)), async {
                        ready.send(inbox).ok().unwrap();
                        stop.await.unwrap();
                    })
                    .await;
                };
                service
                    .scope_with_grant(work, || grant.link_status(), || Some(grant.clone()))
                    .await;
            })
        })
        .await;
        let inbox = inbox.await.unwrap();
        self.connect(&settings).await;
        Owner {
            settings,
            inbox,
            timers,
        }
    }

    async fn connect(&mut self, settings: &Settings) {
        settings.save(true, "Hall Echo").await;
        self.gateway.assert_upgrade(CLAIMED).await;
        // Port OS's Device profile does not admit reminders-provider yet, so the
        // Echo does not declare it (`commands::capabilities`). These tests stand
        // in for a Port OS that does: the declared route also lists it.
        self.gateway.declared().await;
        let reminders = format!("{CAPABILITY_PREFIX}reminders-provider");
        let mut state = self.mock.state.lock().unwrap();
        for interfaces in state.endpoint.declared_routes.values_mut() {
            interfaces.insert(reminders.clone());
        }
    }

    async fn close_owner(&mut self, owner: Owner) {
        owner.settings.close().await;
        self.gateway.assert_disconnect().await;
    }

    async fn close(mut self, owner: Owner) {
        self.close_owner(owner).await;
        self.grant.close().await;
        assert_no_refusals(&self.mock);
    }

    async fn request(&self, name: &str, id: &str, body: &Value) -> Value {
        send(&self.gateway, &command(name, id, DEVICE, body)).await;
        self.response(name, id).await
    }

    async fn response(&self, name: &str, id: &str) -> Value {
        loop {
            if let Some(raw) = receipts(&self.mock)
                .into_iter()
                .find(|reply| reply.correlation_token() == Some(id))
            {
                let raw = raw.json.unwrap();
                assert_eq!(
                    raw["header"],
                    json!({"namespace":format!("{CAPABILITY_PREFIX}reminders-provider"),
                    "name":format!("{name}-response"),"version":"1.0"})
                );
                assert_eq!(raw["target"], json!({"type":"ROUTE","value":DEVICE}));
                assert_eq!(raw["context"], json!({"correlationToken":id}));
                return raw["payload"].clone();
            }
            tokio::task::yield_now().await;
        }
    }

    async fn refuse(&self, name: &str, id: &str, body: &Value, code: &str) -> Value {
        send(&self.gateway, &command(name, id, DEVICE, body)).await;
        assert_reply(&self.mock, id, code).await.json.unwrap()["payload"]["error"].clone()
    }

    async fn create(&self) -> Value {
        let reply = self.request(CREATE_REMINDER, "create", &timer_body()).await;
        assert_eq!(reply, json!({"reminder":timer("1", DUE, NOTES)}));
        reply["reminder"].clone()
    }
}

fn timer_body() -> Value {
    json!({"listId":"echo","title":"Tea timer","notes":NOTES,"dueDate":DUE})
}

fn timer(revision: &str, due: &str, notes: &str) -> Value {
    json!({"reminderId":"w_1","listId":"echo","title":"Tea timer","notes":notes,
        "dueDate":due,"completed":false,"revision":revision})
}

fn list(reminders: &[Value]) -> Value {
    json!({"reminderLists":[{"listId":"echo","title":"Echo"}],"reminders":reminders})
}

fn seed(owner: &Owner, kind: Kind, scope: Scope, label: &str) -> WakeId {
    cron::reminders::arm_test_entry(
        &owner.timers,
        Entry {
            kind,
            scope,
            prompt: format!("Synthetic {label}"),
            params: None,
            label: Some(label.into()),
        },
    )
}

fn schedule(owner: &Owner) -> WakeId {
    seed(
        owner,
        Kind::Cron {
            expr: CronExpr::parse("*/15 * * * *").unwrap(),
            tz: TimeZone::UTC,
            max_fires: None,
            until: None,
        },
        Scope::Durable,
        "Quarter hour",
    )
}

#[tokio::test(start_paused = true)]
async fn create_reminder_arms_timer() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let owner = fixture.owner().await;
        send(
            &fixture.gateway,
            &command(CREATE_REMINDER, "wrong", OTHER_DEVICE, &timer_body()),
        )
        .await;
        let empty = fixture.request(LIST_REMINDERS, "empty", &json!({})).await;
        assert_eq!(empty, list(&[]));
        assert_eq!(receipts(&fixture.mock).len(), 1);
        let frame = command(CREATE_REMINDER, "create", DEVICE, &timer_body());
        send(&fixture.gateway, &frame).await;
        send(&fixture.gateway, &frame).await;
        let created = fixture.response(CREATE_REMINDER, "create").await;
        assert_eq!(created, json!({"reminder":timer("1", DUE, NOTES)}));
        assert_eq!(
            serde_json::from_value::<CreateReminderResponse>(created)
                .unwrap()
                .reminder
                .reminder_id,
            "w_1"
        );
        let listed = fixture.request(LIST_REMINDERS, "read", &json!({"listId":"echo"})).await;
        assert_eq!(listed, list(&[timer("1", DUE, NOTES)]));
        let raw = declaration(&fixture.mock);
        let names: Vec<_> = [
            "speaker",
            "snapshot",
            "assistant-session",
            "reminders-provider",
            "connectivity",
        ]
        .map(|name| json!({"name":format!("{CAPABILITY_PREFIX}{name}"),"version":"1.0"}))
        .into();
        assert_eq!(raw["payload"]["routes"][0]["interfaces"], json!(names));
        fixture.close_owner(owner).await;
        assert_eq!(receipts(&fixture.mock).len(), 3);
        fixture.grant.close().await;
        assert_no_refusals(&fixture.mock);
    })
    .await;
}

fn declaration(mock: &Mock) -> Value {
    mock.state
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter_map(|request| request.json.as_ref())
        .find(|body| body["header"]["name"] == "route-discovery-report")
        .unwrap()
        .clone()
}

#[tokio::test(start_paused = true)]
async fn list_reminders_shows_durable_only() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let owner = fixture.owner().await;
        let first = fixture.create().await;
        assert_eq!(schedule(&owner).0, "w_2");
        assert_eq!(
            seed(&owner, Kind::At(DUE.parse().unwrap()), Scope::Session, "Session only").0,
            "w_3"
        );
        let second = json!({"reminderId":"w_2","listId":"echo","title":"Quarter hour",
            "notes":"Synthetic Quarter hour","dueDate":LATER,"completed":false,"revision":"1"});
        let listed = fixture.request(LIST_REMINDERS, "list", &json!({"listId":"echo"})).await;
        assert_eq!(listed, list(&[first.clone(), second.clone()]));
        let page = fixture.request(LIST_REMINDERS, "page", &json!({"maxResults":1})).await;
        let cursor = format!("{DUE}/w_1");
        let mut expected = list(&[first]);
        expected["nextCursor"] = json!(cursor);
        assert_eq!(page, expected);
        let page = serde_json::from_value::<ListRemindersResponse>(page).unwrap();
        let tail = fixture
            .request(
                LIST_REMINDERS,
                "tail",
                &json!({"maxResults":1,"cursor":page.next_cursor}),
            )
            .await;
        assert_eq!(tail, list(&[second]));
        fixture.close(owner).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn update_due_now_fires_once() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let mut owner = fixture.owner().await;
        fixture.create().await;
        let update = fixture
            .request(
                UPDATE_REMINDER,
                "notes",
                &json!({
                    "reminderId":"w_1","revision":"1","notes":EDITED,
                }),
            )
            .await;
        assert_eq!(update, json!({"reminder":timer("2", DUE, EDITED)}));
        let update = fixture
            .request(
                UPDATE_REMINDER,
                "later",
                &json!({
                    "reminderId":"w_1","revision":"2","dueDate":LATER,
                }),
            )
            .await;
        assert_eq!(update, json!({"reminder":timer("3", LATER, EDITED)}));
        advance(Duration::from_secs(600)).await;
        assert_eq!(owner.inbox.take().map(|_| ()), None);
        let update = fixture
            .request(
                UPDATE_REMINDER,
                "past",
                &json!({
                    "reminderId":"w_1","revision":"3","dueDate":NOW,
                }),
            )
            .await;
        assert_eq!(update, json!({"reminder":timer("4", DUE, EDITED)}));
        assert_wake(&mut owner, "timer", "w_1", "12:10", EDITED).await; // lint-rules: allow-literal fake-clock wake time assertion
        advance(Duration::from_secs(600)).await;
        assert_eq!(fixture.request(LIST_REMINDERS, "after", &json!({})).await, list(&[]));
        assert_eq!(owner.inbox.take().map(|_| ()), None);
        fixture.close(owner).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn update_schedule_due_now_preserves_the_next_occurrence() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let mut owner = fixture.owner().await;
        assert_eq!(schedule(&owner).0, "w_1");
        advance(Duration::from_secs(300)).await;
        let now = "2026-12-11T12:05:00Z";
        let update = fixture
            .request(
                UPDATE_REMINDER,
                "now",
                &json!({
                    "reminderId":"w_1","revision":"1","dueDate":now,
                }),
            )
            .await;
        let edited = serde_json::from_value::<UpdateReminderResponse>(update)
            .unwrap()
            .reminder;
        assert_eq!(
            (
                edited.reminder_id.as_str(),
                edited.due_date.as_deref(),
                edited.revision.as_deref()
            ),
            ("w_1", Some(now), Some("2"))
        );
        assert_wake(&mut owner, "schedule", "w_1", "12:05", "Synthetic Quarter hour").await; // lint-rules: allow-literal fake-clock wake time assertion
        let listed = fixture.request(LIST_REMINDERS, "next", &json!({})).await;
        assert_eq!(
            listed,
            list(&[json!({"reminderId":"w_1","listId":"echo","title":"Quarter hour",
            "notes":"Synthetic Quarter hour","dueDate":LATER,"completed":false,"revision":"3"})])
        );
        fixture.close(owner).await;
    })
    .await;
}

async fn assert_wake(owner: &mut Owner, origin: &str, id: &str, at: &str, text: &str) {
    let pending = owner.inbox.recv().await;
    assert_eq!(pending.wake.origin.name(), origin);
    let mut lines = pending.wake.text.lines();
    assert!(lines.next().unwrap().starts_with(&format!("[Wake {id} · {origin}")));
    assert!(pending.wake.text.contains(&format!("· fired {at} ·")));
    assert_eq!(lines.next(), Some(text));
    pending.settle(Settlement::Delivered);
    assert_eq!(owner.inbox.take().map(|_| ()), None);
}

#[tokio::test(start_paused = true)]
async fn delete_cancels() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let owner = fixture.owner().await;
        fixture.create().await;
        let deleted = fixture
            .request(DELETE_REMINDER, "delete", &json!({"reminderId":"w_1","revision":"1"}))
            .await;
        assert_eq!(deleted, json!({}));
        assert_eq!(
            serde_json::from_value::<DeleteReminderResponse>(deleted).unwrap(),
            DeleteReminderResponse {}
        );
        advance(Duration::from_secs(601)).await;
        assert_eq!(
            fixture.request(LIST_REMINDERS, "cancelled", &json!({})).await,
            list(&[])
        );
        assert_eq!(owner.inbox.take().map(|_| ()), None);
        fixture.close(owner).await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn stale_revision_refused() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let owner = fixture.owner().await;
        fixture.create().await;
        let body = json!({"reminderId":"w_1","revision":"1","dueDate":LATER,"notes":EDITED});
        assert_eq!(
            fixture.request(UPDATE_REMINDER, "winner", &body).await,
            json!({"reminder":timer("2", LATER, EDITED)})
        );
        fixture.close_owner(owner).await;
        let owner = fixture.owner().await;
        let stale = json!({"type":"INVALID_VALUE","family":"REQUEST_INVALID","code":"STALE_REVISION",
            "message":"The reminder has changed. Refresh it and retry."});
        for (name, id, body) in [
            (
                UPDATE_REMINDER,
                "stale-update",
                json!({"reminderId":"w_1","revision":"1","dueDate":NOW,"notes":"Losing edit"}),
            ),
            (
                DELETE_REMINDER,
                "stale-delete",
                json!({"reminderId":"w_1","revision":"1"}),
            ),
        ] {
            assert_eq!(fixture.refuse(name, id, &body, "STALE_REVISION").await, stale);
        }
        assert_eq!(
            fixture.request(LIST_REMINDERS, "unchanged", &json!({})).await,
            list(&[timer("2", LATER, EDITED)])
        );
        assert_eq!(owner.inbox.take().map(|_| ()), None);
        fixture.close(owner).await;
    })
    .await;
}
