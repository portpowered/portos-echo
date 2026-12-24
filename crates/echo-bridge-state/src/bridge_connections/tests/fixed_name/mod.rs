//! T3: sign-ins that come back to `portos-echo.local`: the callback and client
//! document Codex is given, the responder's life, and every way it falls back.
use super::super::{signin::keys::Stored, tools::ConnectionTool};
use super::{
    fake::{DOCS, World, edit, world},
    typed::entry,
};
use axum::{Json, Router, http::StatusCode, routing::get};
use echo_config::ConnectionAuth;
use echo_screen_contract::UiState;
use serde_json::{Value, json};
use std::{net::UdpSocket, time::Duration};

const LOGIN: Duration = Duration::from_secs(300);
const HERE: &str = "127.0.0.1";
const SECRET: &str = "SYNTHETIC_SECRET";

/// Serve a client document that names `client_id`, or itself, and use it.
async fn serve_document(world: &mut World, status: StatusCode, client_id: Option<&str>) -> String {
    let listener = tokio::net::TcpListener::bind((HERE, 0)).await.unwrap();
    let url = format!("http://{}/client.json", listener.local_addr().unwrap()); // lint-rules: allow-literal a loopback client document
    let body = json!({"client_id": client_id.unwrap_or(&url)});
    let answer = get(move || std::future::ready((status, Json(body))));
    let app = Router::new().route("/client.json", answer);
    tokio::spawn(async move { axum::serve(listener, app).await });
    world.owner().options.name.document.clone_from(&url);
    url
}

/// What the last config write says about the way back.
fn way_back(world: &World) -> (&Value, &Value) {
    let params = &world.app.last("config/batchWrite").params;
    (
        edit(params, "mcp_oauth_callback_url").unwrap(),
        edit(params, "mcp_oauth_client_metadata_url").unwrap(),
    )
}

/// Whether no responder holds the name's port.
fn released(world: &mut World) -> bool {
    UdpSocket::bind(world.owner().options.name.group).is_ok()
}

async fn connect(world: &mut World, name: &str) -> (bool, String) {
    let result = world.call(ConnectionTool::Connect, json!({"name": name})).await;
    (!result.is_error, World::text(&result).to_owned())
}

/// The trace's words for how the last connect comes back.
fn traced(world: &World) -> (Value, Value) {
    let rows = world.rows("connection.connect");
    let row = rows.last().unwrap();
    (row["redirect"].clone(), row["fallback"].clone())
}

#[derive(Clone, Copy, Debug)]
enum Out {
    Done,
    Cancelled,
    Replaced,
    Expired,
    Ended,
}

#[tokio::test]
async fn a_named_sign_in_uses_the_name_and_document_until_it_ends_any_way() {
    for out in [Out::Done, Out::Cancelled, Out::Replaced, Out::Expired, Out::Ended] {
        let mut world = world(Some(HERE), LOGIN).await;
        let document = serve_document(&mut world, StatusCode::OK, None).await;
        assert!(connect(&mut world, "Linear").await.0);
        let callback = format!("https://portos-echo.local:{}/callback", world.phone_port); // lint-rules: allow-literal the fixed sign-in name, never contacted
        assert_eq!(way_back(&world), (&json!(callback), &json!(document)));
        assert_eq!(traced(&world), (json!("name"), Value::Null));
        assert!(!world.trace_text().contains("client.json"));
        assert!(!released(&mut world), "{out:?}");

        let owner = world.owner.as_mut().unwrap();
        match out {
            Out::Done => owner.login_completed(&mut world.app, "linear", true).await,
            Out::Ended => owner.end(&mut world.app).await,
            Out::Cancelled => {
                world.call(ConnectionTool::Cancel, json!({})).await;
            }
            Out::Replaced => assert!(connect(&mut world, "Notion").await.0),
            Out::Expired => {
                tokio::time::pause();
                tokio::time::advance(LOGIN).await;
                tokio::time::resume();
                owner.expire(&mut world.app).await;
            }
        }
        assert!(released(&mut world), "{out:?}");
        let next = format!("https://{HERE}:{}/callback", world.phone_port); // lint-rules: allow-literal synthetic callback address, never contacted
        let next = if matches!(out, Out::Replaced) {
            json!(next)
        } else {
            Value::Null
        };
        assert_eq!(way_back(&world), (&next, &Value::Null), "{out:?}");
    }
}

/// Without the document, or without the port, the phone comes back to the IP
/// address and the server registers the Echo, as before.
#[tokio::test]
async fn a_named_sign_in_falls_back_to_the_ip_address() {
    for (status, client_id, held, missing) in [
        (StatusCode::NOT_FOUND, None, false, "document"),
        (StatusCode::OK, Some("another"), false, "document"),
        (StatusCode::OK, None, true, "name"),
    ] {
        let mut world = world(Some(HERE), LOGIN).await;
        serve_document(&mut world, status, client_id).await;
        let holder = held.then(|| UdpSocket::bind(world.owner().options.name.group).unwrap());
        assert!(connect(&mut world, "Linear").await.0);
        let callback = format!("https://{HERE}:{}/callback", world.phone_port); // lint-rules: allow-literal synthetic callback address, never contacted
        assert_eq!(way_back(&world), (&json!(callback), &Value::Null));
        assert_eq!(traced(&world), (json!("address"), json!(missing)));
        drop(holder);
        assert!(released(&mut world));
    }
}

/// The address the page asks the user to register is the one Codex is given.
#[tokio::test]
async fn an_own_app_shows_and_uses_its_exact_redirect_or_is_refused() {
    let mut world = world(Some(HERE), LOGIN).await;
    assert!(connect(&mut world, "Slack").await.0);
    let screens = world.screens();
    let Some(UiState::Connect { authorization_url, .. }) = screens.last() else {
        unreachable!("no QR code on screen");
    };
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .build()
        .unwrap();
    let page = client
        .get(authorization_url)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    // `lukW65nqn7xj` starts the SHA-256 of Slack's server address.
    let callback = format!("https://portos-echo.local:{}/callback/lukW65nqn7xj", world.phone_port); // lint-rules: allow-literal the fixed sign-in name, never contacted
    assert!(page.contains(&format!("<code>{callback}</code>")), "{page}");
    // Settings and `echo-setup` read the same address, for the two such apps.
    let catalog = world.desk().snapshot().catalog;
    let given: Vec<_> = catalog
        .iter()
        .filter(|service| service.redirect_url.is_some())
        .collect();
    assert_eq!(
        given.iter().map(|service| service.name.as_str()).collect::<Vec<_>>(),
        ["slack", "asana"]
    );
    assert_eq!(given[0].redirect_url.as_ref(), Some(&callback));
    assert!(released(&mut world), "the page itself needs no name");

    let app = Stored::app("synthetic-client", SECRET).unwrap();
    world.owner().keys.save("slack", &app).unwrap();
    world.applied(SECRET);
    let holder = UdpSocket::bind(world.owner().options.name.group).unwrap();
    let (started, text) = connect(&mut world, "Slack").await;
    assert!(!started && text.contains("cannot use that name right now"), "{text}");
    assert!(world.app.logins.iter().all(Option::is_none));
    drop(holder);

    assert!(connect(&mut world, "Slack").await.0);
    assert_eq!(way_back(&world), (&json!(callback), &Value::Null));
    assert_eq!(traced(&world), (json!("name"), Value::Null));
}

/// A server of the user's own keeps the IP address, whatever its name.
#[tokio::test]
async fn a_server_added_by_address_keeps_the_ip_address() {
    let mut world = world(Some(HERE), LOGIN).await;
    world.save_list(vec![entry("linear", DOCS, ConnectionAuth::Oauth)]);
    assert!(connect(&mut world, "linear").await.0);
    let callback = format!("https://{HERE}:{}/callback", world.phone_port); // lint-rules: allow-literal synthetic callback address, never contacted
    assert_eq!(way_back(&world), (&json!(callback), &Value::Null));
    assert_eq!(traced(&world), (json!("address"), Value::Null));
}
