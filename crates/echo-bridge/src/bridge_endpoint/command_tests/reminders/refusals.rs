use super::*;

#[tokio::test(start_paused = true)]
async fn reminders_command_refusals_preserve_timers() {
    bridge_mcp::bridge_component::drive(async {
        let mut fixture = Fixture::open().await;
        let settings = Settings::open(
            fixture.home.path(),
            &fixture.mock,
            &fixture.gateway,
            fixture.grant.grant.clone(),
        )
        .await;
        fixture.connect(&settings).await;
        fixture
            .refuse(CREATE_REMINDER, "no-owner", &timer_body(), "NOT_READY")
            .await;
        settings.close().await;
        fixture.gateway.assert_disconnect().await;
        let mut owner = fixture.owner().await;
        let first = fixture.create().await;
        assert_eq!(
            seed(&owner, Kind::At(LATER.parse().unwrap()), Scope::Session, "Session only").0,
            "w_2"
        );
        assert_invalid_requests(&fixture).await;
        assert_eq!(
            fixture.request(LIST_REMINDERS, "last-good", &json!({})).await,
            list(&[first])
        );
        let store = fixture.home.path().join("cron/wakes.json");
        let bytes = fs::read(&store).unwrap();
        fs::rename(&store, store.with_extension("backup")).unwrap();
        fs::create_dir(&store).unwrap();
        let edit = json!({"reminderId":"w_1","revision":"1","dueDate":NOW,"notes":EDITED});
        fixture.refuse(UPDATE_REMINDER, "store-fault", &edit, "NOT_READY").await;
        assert_eq!(
            fixture.request(LIST_REMINDERS, "after-fault", &json!({})).await,
            list(&[timer("1", DUE, NOTES)])
        );
        assert_eq!(owner.inbox.take().map(|_| ()), None);
        fs::remove_dir(&store).unwrap();
        fs::rename(store.with_extension("backup"), &store).unwrap();
        assert_eq!(fs::read(store).unwrap(), bytes);
        advance(Duration::from_secs(600)).await;
        assert_wake(&mut owner, "timer", "w_1", "12:10", NOTES).await; // lint-rules: allow-literal fake-clock wake time assertion
        advance(Duration::from_secs(300)).await;
        assert_wake(&mut owner, "timer", "w_2", "12:15", "Synthetic Session only").await; // lint-rules: allow-literal fake-clock wake time assertion
        fixture.close(owner).await;
    })
    .await;
}

async fn assert_invalid_requests(fixture: &Fixture) {
    for (index, (name, body, code)) in [
        (LIST_REMINDERS, json!({"listId":"other"}), "NOT_FOUND"),
        (
            CREATE_REMINDER,
            json!({"listId":"other","title":"Tea timer","dueDate":DUE}),
            "NOT_FOUND",
        ),
        (
            UPDATE_REMINDER,
            json!({"reminderId":"w_2","revision":"1","dueDate":NOW}),
            "NOT_FOUND",
        ),
        (DELETE_REMINDER, json!({"reminderId":"w_2","revision":"1"}), "NOT_FOUND"),
        (LIST_REMINDERS, json!({"cursor":"bad cursor"}), "INVALID_REQUEST"),
        (
            CREATE_REMINDER,
            json!({"listId":"echo","title":"Tea timer","dueDate":"bad date"}),
            "INVALID_REQUEST",
        ),
        (
            CREATE_REMINDER,
            json!({"listId":"echo","title":"Tea timer","dueDate":NOW}),
            "INVALID_REQUEST",
        ),
        (
            CREATE_REMINDER,
            json!({"listId":"echo","title":"Tea timer"}),
            "NOT_SUPPORTED",
        ),
        (
            UPDATE_REMINDER,
            json!({"reminderId":"w_1","revision":"1","title":"Edited"}),
            "NOT_SUPPORTED",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        fixture.refuse(name, &format!("refusal-{index}"), &body, code).await;
    }
}
