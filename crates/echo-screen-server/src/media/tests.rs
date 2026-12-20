use super::{LatestFrame, MediaReader, Providers};
use echo_contracts::secret::Secret;
use reqwest::{StatusCode, Url};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::sync::mpsc;

#[derive(Default)]
struct Media {
    reads: AtomicUsize,
    frames: AtomicUsize,
}

impl MediaReader for Media {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        match path {
            "/media/photos/test.jpg" => Some(vec![0xff, 0xd8, 0xff, 0xd9]),
            "/media/images/test.png" => Some(b"synthetic PNG bytes".to_vec()),
            _ => None,
        }
    }
}

impl LatestFrame for Media {
    fn latest(&self) -> Option<Vec<u8>> {
        self.frames.fetch_add(1, Ordering::Relaxed);
        None
    }
}

async fn listener() -> (
    crate::ScreenServer,
    reqwest::Client,
    Arc<Media>,
    mpsc::Sender<echo_screen_contract::UiState>,
) {
    let (states, input) = mpsc::channel(1);
    let server = crate::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-media-pair".into()),
        input,
    )
    .await
    .unwrap();
    let media = Arc::new(Media::default());
    assert!(server.set_media(Providers {
        files: Some(media.clone()),
        camera: Some(media.clone()),
        camera_check: None,
    }));
    (server, reqwest::Client::new(), media, states)
}

// T3: the production loopback listener owns admission for both media routes.
#[tokio::test]
async fn route_needs_pairing_token() {
    let (mut server, client, media, _states) = listener().await;
    for path in ["/media/photos/test.jpg", "/camera/latest.jpg"] {
        for query in ["", "?token=wrong", "?token=synthetic-media-pair&token=wrong"] {
            denied(&server, &client, &format!("{path}{query}")).await;
        }
    }
    server.revoke_pairing().await.unwrap();
    for path in ["/media/photos/test.jpg", "/camera/latest.jpg"] {
        denied(&server, &client, &format!("{path}?token=synthetic-media-pair")).await;
    }
    assert_eq!(media.reads.load(Ordering::Relaxed), 0);
    assert_eq!(media.frames.load(Ordering::Relaxed), 0);
    server.shutdown().await.unwrap();
}

async fn denied(server: &crate::ScreenServer, client: &reqwest::Client, path: &str) {
    let response = client.get(loopback_url(server, path)).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
    assert!(response.bytes().await.unwrap().is_empty());
}

fn loopback_url(server: &crate::ScreenServer, path: &str) -> Url {
    let mut base = Url::parse("http://127.0.0.1").unwrap();
    base.set_port(Some(server.bound_addr.port())).unwrap();
    base.join(path).unwrap()
}

// T3: both admitted image formats have exact bodies and private cache policy.
#[tokio::test]
async fn route_serves_photo() {
    let (mut server, client, media, _states) = listener().await;
    for (path, mime, bytes) in [
        ("/media/photos/test.jpg", "image/jpeg", &[0xff, 0xd8, 0xff, 0xd9][..]),
        ("/media/images/test.png", "image/png", &b"synthetic PNG bytes"[..]),
    ] {
        let result = client
            .get(loopback_url(&server, &format!("{path}?token=synthetic-media-pair")))
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::OK);
        assert_eq!(result.headers()["content-type"], mime);
        assert_eq!(result.headers()["cache-control"], "no-store");
        assert_eq!(result.headers()["referrer-policy"], "no-referrer");
        assert_eq!(result.bytes().await.unwrap().as_ref(), bytes);
    }
    for path in [
        "/media/photos/missing.jpg",
        "/media/images/test.svg",
        "/media/photos/nested/file.png",
        "/media/other/test.jpg",
        "/media/photos/%74est.jpg",
    ] {
        let result = client
            .get(loopback_url(&server, &format!("{path}?token=synthetic-media-pair")))
            .send()
            .await
            .unwrap();
        assert_eq!(result.status(), StatusCode::NOT_FOUND, "{path}");
        assert!(result.bytes().await.unwrap().is_empty());
    }
    assert_eq!(media.reads.load(Ordering::Relaxed), 3);
    server.shutdown().await.unwrap();
}
