//! A synthetic token endpoint that refuses every refresh, for the retained M2 sim-fixture journey.
//! Canonical sign-in is app-server-owned; this fixture never imports credentials.
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::task::JoinHandle;

pub struct Auth {
    pub origin: String,
    pub refreshes: Arc<AtomicUsize>,
    task: JoinHandle<()>,
}

impl Auth {
    pub async fn start() -> Result<Self, String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|_| "m2: auth bind")?;
        let origin = format!("http://{}", listener.local_addr().map_err(|_| "m2: auth address")?);
        let refreshes = Arc::new(AtomicUsize::new(0));
        let count = refreshes.clone();
        let app = axum::Router::new().route(
            "/token",
            axum::routing::post(move || {
                count.fetch_add(1, Ordering::SeqCst);
                async {
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        axum::Json(json!({"error":"invalid_grant"})),
                    )
                }
            }),
        );
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            origin,
            refreshes,
            task,
        })
    }

    pub async fn close(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Auth {
    fn drop(&mut self) {
        self.task.abort();
    }
}
