//! T3: the spoof's OAuth authorization server, driven the way Codex drives it.
#![cfg(test)]
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_spoof_mcp::{Fault, Options, Spoof};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::time::Duration;

const VERIFIER: &str = "synthetic-verifier-0123456789-abcdefghijklmnopqrstuvwxyz";
const STATE: &str = "synthetic-state-42";
const PHONE: &str = "https://echo.test:8765/callback"; // lint-rules: allow-literal redirect the spoof only echoes back, never contacted

fn http() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap()
}

async fn oauth_spoof() -> (Spoof, String) {
    let spoof = Spoof::start(Options {
        oauth_server: true,
        token_lifetime: Duration::from_secs(20),
        ..Options::default()
    })
    .await
    .unwrap();
    let origin = spoof.url().trim_end_matches("/mcp").to_owned();
    (spoof, origin)
}

async fn register(origin: &str, redirect: &str) -> reqwest::Response {
    let body = json!({"client_name":"Codex","redirect_uris":[redirect],
        "grant_types":["authorization_code","refresh_token"],
        "token_endpoint_auth_method":"none","response_types":["code"]});
    http()
        .post(format!("{origin}/register"))
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn client_id(origin: &str) -> String {
    let response = register(origin, PHONE).await;
    assert_eq!(response.status(), 201);
    let body: Value = response.json().await.unwrap();
    body["client_id"].as_str().unwrap().to_owned()
}

fn challenge() -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()))
}

async fn authorize(origin: &str, client: &str, pkce: &[(&str, &str)]) -> reqwest::Response {
    let mut query = vec![
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", PHONE),
        ("state", STATE),
        ("resource", "ignored-by-spoof"),
    ];
    query.extend_from_slice(pkce);
    http()
        .get(format!("{origin}/authorize"))
        .query(&query)
        .send()
        .await
        .unwrap()
}

fn query_value(location: &str, key: &str) -> String {
    let query = location.split_once('?').unwrap().1;
    let pair = query
        .split('&')
        .find(|pair| pair.starts_with(&format!("{key}=")))
        .unwrap();
    let raw = &pair[key.len() + 1..];
    raw.replace("%3A", ":").replace("%2F", "/")
}

async fn code(origin: &str, client: &str) -> String {
    let pkce = [
        ("code_challenge", challenge()),
        ("code_challenge_method", "S256".into()),
    ];
    let pkce: Vec<(&str, &str)> = pkce.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let response = authorize(origin, client, &pkce).await;
    assert_eq!(response.status(), 302);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    query_value(&location, "code")
}

async fn token(origin: &str, form: &[(&str, &str)]) -> (u16, Value) {
    let response = http().post(format!("{origin}/token")).form(form).send().await.unwrap();
    (response.status().as_u16(), response.json().await.unwrap())
}

async fn exchange(origin: &str, client: &str, code: &str, verifier: &str) -> (u16, Value) {
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", PHONE),
        ("code_verifier", verifier),
        ("client_id", client),
    ];
    token(origin, &form).await
}

async fn refresh(origin: &str, client: &str, refresh: &str) -> (u16, Value) {
    let form = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
        ("client_id", client),
    ];
    token(origin, &form).await
}

async fn tools_list(spoof: &Spoof, bearer: Option<&str>) -> reqwest::Response {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let request = http().post(spoof.url()).json(&body);
    let request = match bearer {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    request.send().await.unwrap()
}

#[tokio::test]
async fn register_refuses_plain_http_lan_redirect() {
    let (spoof, origin) = oauth_spoof().await;
    let refused = ["http://echo.test:8765/callback", "http://127.0.0.1.echo.test/callback"]; // lint-rules: allow-literal refused redirects, never contacted
    for redirect in refused {
        let response = register(&origin, redirect).await;
        assert_eq!(response.status(), 400, "{redirect}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(
            body,
            json!({"error":"invalid_redirect_uri",
                "error_description":"Redirect URI must use HTTPS unless it is a loopback HTTP URI"})
        );
    }
    spoof.shutdown().await.unwrap();
}

#[tokio::test]
async fn register_accepts_https_lan_and_loopback_http() {
    let (spoof, origin) = oauth_spoof().await;
    let redirects = [
        PHONE,
        "http://127.0.0.1:8766/callback",
        "http://localhost:8766/callback",
        "http://[::1]:8766/callback",
    ];
    for redirect in redirects {
        let response = register(&origin, redirect).await;
        assert_eq!(response.status(), 201, "{redirect}");
        let body: Value = response.json().await.unwrap();
        assert!(body["client_id"].as_str().is_some_and(|id| !id.is_empty()));
        assert_eq!(body["redirect_uris"], json!([redirect]));
        assert_eq!(body["token_endpoint_auth_method"], "none");
    }
    spoof.shutdown().await.unwrap();
}

#[tokio::test]
async fn authorize_redirects_with_iss_and_requires_pkce() {
    let (spoof, origin) = oauth_spoof().await;
    let unauthorized = http().get(spoof.url()).send().await.unwrap();
    assert_eq!(unauthorized.status(), 401);
    let challenge_header = unauthorized.headers()["www-authenticate"].to_str().unwrap().to_owned();
    let resource_url = format!("{origin}/.well-known/oauth-protected-resource");
    assert_eq!(challenge_header, format!("Bearer resource_metadata=\"{resource_url}\""));
    let resource: Value = http().get(&resource_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(resource["resource"], spoof.url());
    assert_eq!(resource["authorization_servers"], json!([origin]));
    let server: Value = http()
        .get(format!("{origin}/.well-known/oauth-authorization-server"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(server["issuer"], origin);
    assert_eq!(server["authorization_response_iss_parameter_supported"], true);
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(server["authorization_endpoint"], format!("{origin}/authorize"));
    let client = client_id(&origin).await;
    assert_eq!(authorize(&origin, &client, &[]).await.status(), 400);
    let plain = [("code_challenge", VERIFIER), ("code_challenge_method", "plain")];
    assert_eq!(authorize(&origin, &client, &plain).await.status(), 400);
    let challenge = challenge();
    let s256 = [
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ];
    let response = authorize(&origin, &client, &s256).await;
    assert_eq!(response.status(), 302);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    assert!(location.starts_with(&format!("{PHONE}?code=")), "{location}");
    assert_eq!(query_value(&location, "state"), STATE);
    assert_eq!(query_value(&location, "iss"), origin);
    let other = authorize(&origin, "unknown-client", &s256).await;
    assert_eq!(other.status(), 400);
    spoof.shutdown().await.unwrap();
}

#[tokio::test]
async fn token_exchange_and_refresh() {
    let (spoof, origin) = oauth_spoof().await;
    let client = client_id(&origin).await;
    assert_eq!(tools_list(&spoof, None).await.status(), 401);
    let code = code(&origin, &client).await;
    let (status, body) = exchange(&origin, &client, &code, "wrong-verifier").await;
    assert_eq!((status, body["error"].as_str()), (400, Some("invalid_grant")));
    let code = self::code(&origin, &client).await;
    let (status, body) = exchange(&origin, &client, &code, VERIFIER).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        (body["token_type"].as_str(), body["expires_in"].as_u64()),
        (Some("Bearer"), Some(20))
    );
    let access = body["access_token"].as_str().unwrap().to_owned();
    let refresh_token = body["refresh_token"].as_str().unwrap().to_owned();
    let (reused, _) = exchange(&origin, &client, &code, VERIFIER).await;
    assert_eq!(reused, 400);
    assert_eq!(tools_list(&spoof, Some(&access)).await.status(), 200);
    let (status, body) = refresh(&origin, &client, &refresh_token).await;
    assert_eq!(status, 200, "{body}");
    let renewed = body["access_token"].as_str().unwrap().to_owned();
    assert_ne!(renewed, access);
    assert_eq!(body["refresh_token"].as_str(), Some(refresh_token.as_str()));
    assert_eq!(tools_list(&spoof, Some(&renewed)).await.status(), 200);
    assert_eq!(refresh(&origin, "other-client", &refresh_token).await.0, 400);
    spoof.shutdown().await.unwrap();
}

#[tokio::test]
async fn expired_tokens_get_401() {
    let (spoof, origin) = oauth_spoof().await;
    let client = client_id(&origin).await;
    let code = code(&origin, &client).await;
    let (_, body) = exchange(&origin, &client, &code, VERIFIER).await;
    let access = body["access_token"].as_str().unwrap().to_owned();
    let refresh_token = body["refresh_token"].as_str().unwrap().to_owned();
    let issued: Vec<String> = spoof
        .issued_secrets()
        .unwrap()
        .iter()
        .map(|s| s.expose().clone())
        .collect();
    for secret in [&access, &refresh_token, &code, &STATE.to_owned()] {
        assert!(issued.contains(secret));
    }
    spoof.set_fault(Fault::ExpireTokens).unwrap();
    let expired = tools_list(&spoof, Some(&access)).await;
    assert_eq!(expired.status(), 401);
    assert!(expired.headers().contains_key("www-authenticate"));
    let (status, body) = refresh(&origin, &client, &refresh_token).await;
    assert_eq!((status, body["error"].as_str()), (400, Some("invalid_grant")));
    let code = self::code(&origin, &client).await;
    let (status, body) = exchange(&origin, &client, &code, VERIFIER).await;
    assert_eq!(status, 200, "sign-in again after expiry: {body}");
    let fresh = body["access_token"].as_str().unwrap();
    assert_eq!(tools_list(&spoof, Some(fresh)).await.status(), 200);
    spoof.shutdown().await.unwrap();
}
