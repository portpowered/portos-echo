//! Loopback OAuth 2.1 authorization server, enabled by `Options::oauth_server`.
//! Discovery, dynamic registration, PKCE S256 authorization with an `iss`
//! response parameter, and the code and refresh grants, as Codex drives them.
use crate::State;
use crate::spoof_grants::{Grants, encode, redirect_permitted, s256};
use axum::{
    Form, Json, Router,
    extract::{Query, State as AxumState},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Params = HashMap<String, String>;

pub(crate) struct OAuth {
    issuer: String,
    lifetime: Duration,
    grants: Mutex<Grants>,
}

impl OAuth {
    pub(crate) fn new(issuer: String, lifetime: Duration) -> Self {
        Self {
            issuer: issuer.clone(),
            lifetime,
            grants: Mutex::new(Grants::new(issuer)),
        }
    }

    pub(crate) fn with<T>(&self, action: impl FnOnce(&mut Grants) -> T) -> Option<T> {
        self.grants.lock().ok().map(|mut grants| action(&mut grants))
    }

    pub(crate) fn accepts(&self, bearer: &str) -> bool {
        self.with(|grants| grants.accepts(bearer)).unwrap_or(false)
    }

    /// The 401 challenge that points a client at protected-resource metadata.
    pub(crate) fn challenge(&self) -> Response {
        let value = format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
            self.issuer
        );
        let mut response = StatusCode::UNAUTHORIZED.into_response();
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, value);
        }
        response
    }

    pub(crate) fn protected_resource(&self) -> Value {
        json!({"resource": format!("{}/mcp", self.issuer),
            "authorization_servers": [self.issuer], "bearer_methods_supported": ["header"]})
    }

    fn server_metadata(&self) -> Value {
        let issuer = &self.issuer;
        json!({"issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "registration_endpoint": format!("{issuer}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "authorization_response_iss_parameter_supported": true})
    }
}

pub(crate) fn routes(router: Router<Arc<State>>) -> Router<Arc<State>> {
    router
        .route("/.well-known/oauth-authorization-server", get(server_metadata))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource_metadata))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
}

fn refusal(status: StatusCode, error: &str, description: Option<&str>) -> Response {
    let mut body = json!({"error": error});
    if let Some(text) = description {
        body["error_description"] = text.into();
    }
    (status, Json(body)).into_response()
}

fn unavailable() -> Response {
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

async fn server_metadata(AxumState(state): AxumState<Arc<State>>) -> Response {
    state.oauth.as_ref().map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |server| Json(server.server_metadata()).into_response(),
    )
}

async fn resource_metadata(AxumState(state): AxumState<Arc<State>>) -> Response {
    state.oauth.as_ref().map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |server| Json(server.protected_resource()).into_response(),
    )
}

async fn register(AxumState(state): AxumState<Arc<State>>, Json(body): Json<Value>) -> Response {
    let Some(server) = state.oauth.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let redirects: Vec<String> = body["redirect_uris"].as_array().map_or_else(Vec::new, |values| {
        values.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
    });
    if redirects.is_empty() {
        return refusal(StatusCode::BAD_REQUEST, "invalid_client_metadata", None);
    }
    if !redirects.iter().all(|value| redirect_permitted(value)) {
        let text = "Redirect URI must use HTTPS unless it is a loopback HTTP URI";
        return refusal(StatusCode::BAD_REQUEST, "invalid_redirect_uri", Some(text));
    }
    let Some(id) = server.with(|grants| grants.register(redirects.clone())) else {
        return unavailable();
    };
    let reply = json!({"client_id": id, "client_name": body["client_name"], "redirect_uris": redirects,
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none"});
    (StatusCode::CREATED, Json(reply)).into_response()
}

async fn authorize(AxumState(state): AxumState<Arc<State>>, Query(query): Query<Params>) -> Response {
    let Some(server) = state.oauth.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let field = |name: &str| query.get(name).map_or("", String::as_str);
    let (client, redirect, state_value) = (field("client_id"), field("redirect_uri"), field("state"));
    let Some(known) = server.with(|grants| grants.redirect_allowed(client, redirect)) else {
        return unavailable();
    };
    if !known || field("response_type") != "code" || state_value.is_empty() {
        return refusal(StatusCode::BAD_REQUEST, "invalid_request", None);
    }
    let challenge = field("code_challenge");
    if challenge.is_empty() || field("code_challenge_method") != "S256" {
        return refusal(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            Some("PKCE S256 is required"),
        );
    }
    let Some(code) = server.with(|grants| {
        grants.remember(state_value);
        grants.grant_code(client, redirect, challenge)
    }) else {
        return unavailable();
    };
    let separator = if redirect.contains('?') { '&' } else { '?' };
    let location = format!(
        "{redirect}{separator}code={}&state={}&iss={}",
        encode(&code),
        encode(state_value),
        encode(&server.issuer)
    );
    match HeaderValue::from_str(&location) {
        Ok(value) => (StatusCode::FOUND, [(header::LOCATION, value)]).into_response(),
        Err(_) => refusal(StatusCode::BAD_REQUEST, "invalid_request", None),
    }
}

async fn token(AxumState(state): AxumState<Arc<State>>, Form(form): Form<Params>) -> Response {
    let Some(server) = state.oauth.as_ref() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let field = |name: &str| form.get(name).map_or("", String::as_str);
    let grant = match field("grant_type") {
        "authorization_code" => server.with(|grants| exchange(grants, &field)),
        "refresh_token" => server.with(|grants| renew(grants, &field)),
        _ => return refusal(StatusCode::BAD_REQUEST, "unsupported_grant_type", None),
    };
    match grant {
        None => unavailable(),
        Some(None) => refusal(StatusCode::BAD_REQUEST, "invalid_grant", None),
        Some(Some((access, refresh))) => Json(json!({"access_token": access, "token_type": "Bearer",
            "expires_in": server.lifetime.as_secs(), "refresh_token": refresh}))
        .into_response(),
    }
}

fn exchange<'a>(grants: &mut Grants, field: &impl Fn(&str) -> &'a str) -> Option<(String, String)> {
    let code = grants.take_code(field("code"))?;
    let verified = code.client == field("client_id")
        && code.redirect == field("redirect_uri")
        && s256(field("code_verifier")) == code.challenge;
    verified.then(|| (grants.issue_access(), grants.issue_refresh(&code.client)))
}

/// Refresh tokens are not rotated: a client may refresh many times per turn.
fn renew<'a>(grants: &mut Grants, field: &impl Fn(&str) -> &'a str) -> Option<(String, String)> {
    let refresh = field("refresh_token");
    grants
        .refresh_valid(refresh, field("client_id"))
        .then(|| (grants.issue_access(), refresh.to_owned()))
}
