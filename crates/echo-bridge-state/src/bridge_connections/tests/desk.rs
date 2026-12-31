//! T3: the Settings page's owner beside a call's on the same files and board,
//! and a page sign-in with no call open.
use super::super::{
    driver::{ConnectionDriver, ConnectionWiring},
    owner::AppServer,
    signin::{
        ConnectionDesk, Refusal,
        runner::{Completions, drive},
    },
    tools::ConnectionTool,
};
use super::fake::{DOCS, FakeApp, THREAD, World, denial, pump, world};
use echo_config::SettingsConnection;
use echo_screen_contract::settings_v2::{
    ConnectionApprovalV2, ConnectionAuthV2, ConnectionInputV2, ConnectionStatusV2, ConnectionsV2,
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;

const LOGIN: Duration = Duration::from_secs(300);
const SECRET: &str = "SYNTHETIC_SECRET";

async fn operate(desk: &mut ConnectionDesk, mut operation: Value) -> Result<ConnectionsV2, Refusal> {
    operation["version"] = json!(2);
    desk.operate(serde_json::from_value(operation).unwrap()).await
}

fn connect_docs() -> Value {
    json!({"operation": "connect", "name": "docs", "url": DOCS, "auth": "key"})
}

#[tokio::test]
async fn the_page_and_the_voice_act_on_one_list() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let mut desk = world.desk();
    let snapshot = operate(&mut desk, connect_docs()).await.unwrap();
    let card = snapshot.signin.unwrap();
    assert_eq!((card.name.as_str(), card.input), ("docs", ConnectionInputV2::Key));
    // Nothing is saved until the key is there, and the voice starts no second one.
    assert_eq!(snapshot.connections, []);
    let busy = world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    assert!(World::text(&busy).contains("Another sign-in"), "{}", World::text(&busy));

    assert!(desk.store_key("docs", "two words").await.is_err());
    let snapshot = desk.store_key("docs", SECRET).await.unwrap();
    assert!(snapshot.signin.is_none() && !world.phone_open());
    let docs = &snapshot.connections[0];
    assert_eq!((docs.status, docs.key_set), (ConnectionStatusV2::Pending, true));
    assert!(!serde_json::to_string(&snapshot).unwrap().contains(SECRET));

    let approval = json!({"operation": "set_approval", "name": "docs", "approval": "read_only"});
    let snapshot = operate(&mut desk, approval).await.unwrap();
    assert_eq!(snapshot.connections[0].approval, ConnectionApprovalV2::ReadOnly);
    let list = world.call(ConnectionTool::List, json!({})).await;
    assert!(
        World::text(&list).contains("docs ready_after"),
        "{}",
        World::text(&list)
    );

    // The voice removes it, with its key; the page sees it gone.
    let gone = world.call(ConnectionTool::Disconnect, json!({"name": "docs"})).await;
    assert!(!gone.is_error);
    assert!(!world.key_file("docs.key").exists());
    assert_eq!(desk.snapshot().connections, []);
    let again = json!({"operation": "disconnect", "name": "docs", "confirm": true});
    assert!(operate(&mut desk, again).await.is_err());
}

/// A list saved before the catalog gained the name: it stays the user's server,
/// and a new connect cannot take a catalog service's name for an address.
#[tokio::test]
async fn a_users_server_with_a_catalog_name_is_not_shown_as_the_service() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let mut desk = world.desk();
    for name in ["gmail", "Google Mail"] {
        let taken = json!({"operation": "connect", "name": name, "url": DOCS});
        let Refusal(reason) = operate(&mut desk, taken).await.unwrap_err();
        assert!(reason.contains("already knows"), "{reason}");
        let voice = json!({"name": name, "url": DOCS});
        let voice = world.call(ConnectionTool::Connect, voice).await;
        assert!(voice.is_error && World::text(&voice).contains("already knows"));
    }
    let offered = |list: &ConnectionsV2| list.catalog.iter().any(|entry| entry.name == "gmail");
    assert!(offered(&desk.snapshot()) && world.saved().is_empty());

    world.save_list(vec![SettingsConnection {
        name: "github".into(),
        url: Some(DOCS.into()),
        ..Default::default()
    }]);
    let snapshot = desk.snapshot();
    assert!(snapshot.catalog.iter().all(|entry| entry.name != "github"));
    let own = &snapshot.connections[0];
    assert_eq!((own.display_name.as_str(), &own.picture), ("github", &None));
    assert_eq!(own.auth, ConnectionAuthV2::Oauth);
    // By name the voice signs in to the user's server, not with GitHub's key.
    let result = world.call(ConnectionTool::Connect, json!({"name": "GitHub"})).await;
    assert!(
        World::text(&result).contains("QR code for github is"),
        "{}",
        World::text(&result)
    );
    assert_eq!(world.app.last("mcpServer/oauth/login").params["name"], "github");
    assert_eq!(world.saved()[0].url.as_deref(), Some(DOCS));

    world.call(ConnectionTool::Disconnect, json!({"name": "github"})).await;
    let snapshot = desk.snapshot();
    let github = snapshot.catalog.iter().find(|entry| entry.name == "github").unwrap();
    assert!(github.picture.is_some() && snapshot.connections.is_empty());
}

#[tokio::test]
async fn the_page_shows_and_cancels_the_voices_sign_in() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let mut desk = world.desk();
    world.call(ConnectionTool::Connect, json!({"name": "notion"})).await;
    let card = desk.snapshot().signin.unwrap();
    assert_eq!((card.name.as_str(), card.input), ("notion", ConnectionInputV2::Signin));
    operate(&mut desk, json!({"operation": "cancel"})).await.unwrap();
    world.react().await;
    assert_eq!(world.codex_line().await, denial());
    assert!(desk.snapshot().signin.is_none() && !world.phone_open());
}

/// The fake app server as the hand-off's: it reports one finished login.
struct HandOff<'a>(&'a mut FakeApp, Option<(String, bool)>);

impl AppServer for HandOff<'_> {
    fn thread(&self) -> &'static str {
        ""
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, crate::Error> {
        self.0.request(method, params).await
    }

    fn await_login(&mut self, name: Option<&str>) {
        self.0.await_login(name);
    }
}

impl Completions for HandOff<'_> {
    fn completed(&mut self) -> impl Future<Output = Option<(String, bool)>> {
        std::future::ready(self.1.take())
    }
}

#[tokio::test]
async fn a_page_sign_in_waits_for_the_hand_off_and_finishes_there() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let mut desk = world.desk();
    let board = world.owner().board.clone();
    let connect = json!({"operation": "connect", "name": "notion"});
    let snapshot = operate(&mut desk, connect.clone()).await.unwrap();
    assert_eq!(snapshot.connections[0].status, ConnectionStatusV2::Pending);
    board.requested().await;
    let snapshot = operate(&mut desk, json!({"operation": "cancel"})).await.unwrap();
    assert_eq!(snapshot.connections[0].status, ConnectionStatusV2::NeedsSignin);

    operate(&mut desk, connect).await.unwrap();
    world.app.statuses = vec![json!({"name": "notion", "authStatus": "oAuth"})];
    let owner = world.owner.take().unwrap();
    let mut app = HandOff(&mut world.app, Some(("notion".into(), true)));
    drive(owner, &mut app, std::future::pending()).await;
    let methods = world.app.methods();
    assert!(methods.contains(&"mcpServer/oauth/login"));
    // There is no conversation to tell.
    assert!(!methods.contains(&"thread/realtime/appendText"));
    let snapshot = desk.snapshot();
    assert_eq!(snapshot.connections[0].status, ConnectionStatusV2::Connected);
    assert!(snapshot.signin.is_none() && snapshot.message.is_none());
}

#[tokio::test]
async fn a_running_call_follows_the_page() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let mut desk = world.desk();
    let (_requests, receiver) = mpsc::channel(1);
    let wiring = ConnectionWiring {
        owner: world.owner.take().unwrap(),
        requests: receiver,
        cancels: None,
    };
    let mut driver = ConnectionDriver::new(wiring, THREAD.into());
    // Reading the page asks Codex where its servers stand, once in a while.
    let _ = (desk.snapshot(), desk.snapshot());
    let steps = std::cell::Cell::new(0);
    let after = |wanted: usize| {
        let steps = &steps;
        move |_: &ConnectionDriver| {
            steps.set(steps.get() + 1);
            steps.get() > wanted
        }
    };
    // One look: start, one request, finish.
    pump(&mut driver, &mut world.app, after(3)).await;
    assert_eq!(world.app.methods(), ["mcpServerStatus/list"]);
    // A changed list is rendered again: start, three requests, finish.
    desk.store_key("docs", SECRET).await.unwrap_err();
    operate(&mut desk, connect_docs()).await.unwrap();
    desk.store_key("docs", SECRET).await.unwrap();
    steps.set(0);
    pump(&mut driver, &mut world.app, after(5)).await;
    let rendered = ["config/batchWrite", "config/mcpServer/reload", "mcpServerStatus/list"];
    assert_eq!(world.app.methods()[1..], rendered);
}
