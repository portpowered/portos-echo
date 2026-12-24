//! T3: the one-time page on the real front, with a voice call's owner: a key,
//! its expiry, the user's own app and Google's pasted address.
use super::super::{
    signin::{
        keys::Stored,
        one_time::{Answer, Ask, Fields, OneTime},
    },
    tools::ConnectionTool,
};
use super::fake::{DOCS, STATE, World, chatgpt_world, edit, login_url, world};
use axum::{body::Body, extract::Request};
use echo_config::{ConnectionAuth, SettingsConnection};
use echo_screen_contract::UiState;
use serde_json::json;
use std::time::Duration;

const LOGIN: Duration = Duration::from_secs(300);
const SECRET: &str = "SYNTHETIC_SECRET";

pub(super) fn entry(name: &str, url: &str, auth: ConnectionAuth) -> SettingsConnection {
    SettingsConnection {
        name: name.into(),
        url: Some(url.into()),
        auth: Some(auth),
        ..Default::default()
    }
}

/// The path of the one-time page the QR code on screen holds.
fn page_path(world: &mut World) -> String {
    let screens = world.screens();
    let Some(UiState::Connect { authorization_url, .. }) = screens.last() else {
        unreachable!("no QR code on screen");
    };
    let origin = format!("https://echo.test:{}", world.phone_port); // lint-rules: allow-literal synthetic page address, never contacted
    let path = authorization_url.strip_prefix(&origin).unwrap();
    assert!(path.starts_with("/key/") && path.len() == 37, "{path}");
    path.to_owned()
}

fn phone(world: &World, path: &str) -> (reqwest::Client, String) {
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .build()
        .unwrap();
    (client, format!("https://127.0.0.1:{}{path}", world.phone_port)) // lint-rules: allow-literal the loopback callback front
}

/// Submit one field and let the owner answer it.
async fn submit(world: &mut World, path: &str, form: &[(&str, &str)]) -> (u16, String) {
    let (client, url) = phone(world, path);
    let post = client.post(url).form(form).send();
    let (response, ()) = tokio::join!(post, world.react());
    let response = response.unwrap();
    (response.status().as_u16(), response.text().await.unwrap())
}

#[tokio::test]
async fn a_key_typed_on_the_phone_is_stored_and_named_never_shown() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let header = Some("X-Docs-Key".to_owned());
    world.save_list(vec![SettingsConnection {
        header,
        ..entry("docs", DOCS, ConnectionAuth::Key)
    }]);
    let restart = world.owner().board.secrets();
    let result = world.call(ConnectionTool::Connect, json!({"name": "docs"})).await;
    assert!(
        World::text(&result).contains("paste your docs key"),
        "{}",
        World::text(&result)
    );
    let path = page_path(&mut world);
    let (client, url) = phone(&world, &path);
    let form = client.get(&url).send().await.unwrap();
    assert_eq!(form.headers()["cache-control"], "no-store");
    assert!(form.text().await.unwrap().contains("name=\"key\""));

    let (status, page) = submit(&mut world, &path, &[("key", "two words")]).await;
    assert_eq!(status, 422);
    assert!(!page.contains("two words"));
    assert!(!restart.has_changed().unwrap());
    let (status, page) = submit(&mut world, &path, &[("key", SECRET)]).await;
    assert_eq!(status, 200);
    assert!(page.contains("Saved"));

    assert!(!world.phone_open() && !world.owner().waiting());
    assert!(restart.has_changed().unwrap());
    assert_eq!(
        std::fs::read_to_string(world.key_file("docs.key")).unwrap(),
        format!("{SECRET}\n")
    );
    let servers = edit(&world.app.last("config/batchWrite").params, "mcp_servers").unwrap();
    assert_eq!(
        servers["docs"]["env_http_headers"],
        json!({"X-Docs-Key": "ECHO_MCP_DOCS_KEY"})
    );
    let kinds: Vec<_> = world
        .rows("connection.key")
        .iter()
        .map(|row| row["kind"].clone())
        .collect();
    assert_eq!(kinds, ["key"]);
    // The secret is in its file only: no request, saved list, trace or screen.
    let requests: String = world.app.seen.iter().map(|seen| seen.params.to_string()).collect();
    let overlay = std::fs::read_to_string(world.home().join("settings.toml")).unwrap();
    let screens = format!("{:?}", world.screens());
    for place in [requests, overlay, world.trace_text(), screens, page] {
        assert!(!place.contains(SECRET), "{place}");
    }
    let list = world.call(ConnectionTool::List, json!({})).await;
    assert!(
        World::text(&list).contains("docs ready_after_this_conversation"),
        "{}",
        World::text(&list)
    );
}

/// A catalog service that Codex cannot sign in to by itself: the voice opens
/// the page for its app or key, also when it falls back from ChatGPT.
#[tokio::test]
async fn a_service_that_needs_an_app_or_a_key_gets_the_page_not_a_sign_in() {
    let steps = [
        (
            "Gmail",
            "of your own Gmail app",
            "client_secret",
            "console.cloud.google.com",
        ),
        ("git hub", "paste your GitHub key", "\"key\"", "github.com/settings"),
    ];
    for mut world in [
        world(Some("echo.test"), LOGIN).await,
        chatgpt_world(Some("echo.test"), LOGIN).await,
    ] {
        for (name, task, field, setup) in steps {
            let result = world.call(ConnectionTool::Connect, json!({"name": name})).await;
            assert!(
                !result.is_error && World::text(&result).contains(task),
                "{}",
                World::text(&result)
            );
            let path = page_path(&mut world);
            let (client, url) = phone(&world, &path);
            let form = client.get(url).send().await.unwrap().text().await.unwrap();
            assert!(form.contains(field) && form.contains(setup), "{form}");
        }
        assert!(world.app.logins.is_empty());
        assert!(!world.app.methods().contains(&"mcpServer/oauth/login"));
    }
}

#[tokio::test]
async fn an_unused_key_page_closes_at_its_deadline() {
    let mut world = world(Some("echo.test"), Duration::from_hours(1)).await;
    world.save_list(vec![entry("docs", DOCS, ConnectionAuth::Key)]);
    world.call(ConnectionTool::Connect, json!({"name": "docs"})).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_mins(5)).await;
    tokio::time::resume();
    world.owner.as_mut().unwrap().expire(&mut world.app).await;
    assert!(!world.phone_open() && !world.owner().waiting());
    assert!(world.owner().board.card().is_none());
    assert!(world.owner().board.message().unwrap().contains("closed before"));
    assert!(!world.key_file("docs.key").exists());
    assert!(world.codex_quiet());
}

/// One accepted submit: a refused one may be corrected, a second is turned away.
#[tokio::test]
async fn the_page_takes_one_accepted_submit() {
    let mut owner = OneTime::new(Ask::Key, "Docs <b>").unwrap();
    let page = owner.page();
    let post = || {
        Request::post(owner.path())
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from("key=SYNTHETIC%2BKEY"))
            .unwrap()
    };
    let (first, second, third) = (post(), post(), post());
    let answers = async {
        for answer in [Answer::Again("Try again."), Answer::Done("Saved.")] {
            let submission = owner.next().await;
            let Fields { key, .. } = submission.fields;
            assert_eq!(key, "SYNTHETIC+KEY");
            assert!(submission.answer.send(answer).is_ok());
        }
    };
    let submits = async {
        let mut statuses = Vec::new();
        for request in [first, second, third] {
            statuses.push(page.answer(request).await.status().as_u16());
        }
        statuses
    };
    let ((), statuses) = tokio::join!(answers, submits);
    assert_eq!(statuses, [422, 200, 410]);
}

#[tokio::test]
async fn an_own_app_is_typed_first_and_signs_in_after_the_restart() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    world.save_list(vec![entry("docs", DOCS, ConnectionAuth::OwnApp)]);
    world.call(ConnectionTool::Connect, json!({"name": "docs"})).await;
    let path = page_path(&mut world);
    let form = [("client_id", "synthetic-client"), ("client_secret", SECRET)];
    assert_eq!(submit(&mut world, &path, &form).await.0, 200);
    let params = &world.app.last("config/batchWrite").params;
    let oauth = &edit(params, "mcp_servers").unwrap()["docs"]["oauth"];
    let expected = json!({"client_id": "synthetic-client", "client_secret_env_var": "ECHO_MCP_DOCS_KEY"});
    assert_eq!(oauth, &expected);
    assert!(!params.to_string().contains(SECRET));
    let early = world.call(ConnectionTool::Connect, json!({"name": "docs"})).await;
    assert!(early.is_error && World::text(&early).contains("after this conversation"));

    world.applied(SECRET);
    let result = world.call(ConnectionTool::Connect, json!({"name": "docs"})).await;
    assert!(!result.is_error, "{}", World::text(&result));
    assert_eq!(world.app.last("mcpServer/oauth/login").params["name"], "docs");
}

#[tokio::test]
async fn google_signs_in_with_the_address_pasted_on_the_page() {
    let mut world = world(Some("echo.test"), LOGIN).await;
    let gmail = "https://gmailmcp.googleapis.com/mcp/v1"; // lint-rules: allow-literal a loopback-only service's address, never contacted
    world.save_list(vec![entry("mail", gmail, ConnectionAuth::OwnApp)]);
    let app = Stored::app("synthetic-client", SECRET).unwrap();
    world.owner().keys.save("mail", &app).unwrap();
    world.applied(SECRET);
    let result = world.call(ConnectionTool::Connect, json!({"name": "mail"})).await;
    assert!(!result.is_error, "{}", World::text(&result));
    // Codex keeps its own loopback redirect.
    let callback = edit(&world.app.last("config/batchWrite").params, "mcp_oauth_callback_url");
    assert!(callback.is_none_or(serde_json::Value::is_null));
    let path = page_path(&mut world);
    let (client, url) = phone(&world, &path);
    let form = client.get(url).send().await.unwrap().text().await.unwrap();
    assert!(form.contains(&login_url().replace('&', "&amp;")), "{form}");

    let port = world.owner().options.codex_port;
    let redirect = format!("http://127.0.0.1:{port}/callback?state={STATE}&code=c%2F1"); // lint-rules: allow-literal synthetic loopback redirect
    let other = redirect.replace(STATE, "other");
    assert_eq!(submit(&mut world, &path, &[("address", &other)]).await.0, 422);
    assert!(world.codex_quiet());
    assert_eq!(submit(&mut world, &path, &[("address", &redirect)]).await.0, 200);
    assert_eq!(
        world.codex_line().await,
        format!("GET /callback?state={STATE}&code=c%2F1 HTTP/1.1")
    );
    // Codex's completion ends the sign-in, as with any other.
    assert!(world.owner().waiting());
    let owner = world.owner.as_mut().unwrap();
    owner.login_completed(&mut world.app, "mail", true).await;
    assert_eq!(world.rows("connection.login")[0]["callbacks"], 1);
    assert!(!world.phone_open());
}
