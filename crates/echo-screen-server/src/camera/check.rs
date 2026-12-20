//! The camera self-check route on the paired screen listener. The bridge runs
//! one still and a short stream under the snapshot's rules and answers the
//! shutter state, the camera the app opened, sizes and timings: numbers and
//! fixed words, never pixels. `echo-setup doctor` posts here over its forward.
use crate::screen_http::{HttpState, authorized};
use axum::{
    Json,
    extract::{OriginalUri, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{future::Future, pin::Pin};

pub const PATH: &str = "/_screen/camera-check/v1";

pub type CheckFuture<'a> = Pin<Box<dyn Future<Output = serde_json::Value> + Send + 'a>>;

/// Runs the camera self-check; the bridge's own camera implements it.
pub trait CameraCheck: Send + Sync {
    fn check(&self) -> CheckFuture<'_>;
}

pub(crate) async fn post(State(state): State<HttpState>, OriginalUri(uri): OriginalUri) -> Response {
    if !authorized(&*state.core.lock().await, &uri) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.stop.borrow() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some(check) = state.media.get().and_then(|providers| providers.camera_check.clone()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(check.check().await).into_response()
}

#[cfg(test)]
mod tests {
    use super::{CameraCheck, CheckFuture, PATH};
    use crate::media::Providers;
    use echo_contracts::secret::Secret;
    use reqwest::{StatusCode, Url};
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct Counted(AtomicUsize);

    impl CameraCheck for Counted {
        fn check(&self) -> CheckFuture<'_> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { json!({"version":1,"verdict":"shuttered","shutter":"closed"}) })
        }
    }

    // T3: the production loopback listener admits the check only with the pairing token.
    #[tokio::test]
    async fn camera_check_route_needs_the_pairing_and_answers_the_report() {
        let (_states, input) = tokio::sync::mpsc::channel(1);
        let mut server = crate::serve(
            ([127, 0, 0, 1], 0).into(),
            Secret::new("synthetic-check-pair".into()),
            input,
        )
        .await
        .unwrap();
        let client = reqwest::Client::new();
        let url = |query: &str| {
            let mut url = Url::parse("http://127.0.0.1").unwrap();
            url.set_port(Some(server.bound_addr.port())).unwrap();
            url.set_path(PATH);
            url.set_query(Some(query));
            url
        };
        let post = |query: &'static str| client.post(url(query)).send();
        assert_eq!(
            post("token=synthetic-check-pair").await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        let check = Arc::new(Counted::default());
        assert!(server.set_media(Providers {
            files: None,
            camera: None,
            camera_check: Some(check.clone()),
        }));
        for query in ["", "token=wrong", "token=synthetic-check-pair&token=wrong"] {
            assert_eq!(post(query).await.unwrap().status(), StatusCode::UNAUTHORIZED, "{query}");
        }
        assert_eq!(check.0.load(Ordering::SeqCst), 0);
        let answer = post("token=synthetic-check-pair").await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.headers()["cache-control"], "no-store");
        let body: serde_json::Value = serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap();
        assert_eq!(body, json!({"version":1,"verdict":"shuttered","shutter":"closed"}));
        assert_eq!(check.0.load(Ordering::SeqCst), 1);
        server.shutdown().await.unwrap();
    }
}
