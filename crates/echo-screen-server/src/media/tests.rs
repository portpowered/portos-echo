use echo_contracts::secret::Secret;
use reqwest::StatusCode;
use tokio::sync::mpsc;

// T3: the production loopback listener owns admission for both media routes.
#[tokio::test]
async fn route_needs_pairing_token() {
    let (_states, input) = mpsc::channel(1);
    let mut server = crate::serve(
        ([127, 0, 0, 1], 0).into(),
        Secret::new("synthetic-media-pair".into()),
        input,
    )
    .await
    .unwrap();
    let client = reqwest::Client::new();
    for path in ["/media/photos/test.jpg", "/camera/latest.jpg"] {
        let response = client
            .get(format!("http://{}{path}", server.bound_addr))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert!(response.bytes().await.unwrap().is_empty());
    }
    server.shutdown().await.unwrap();
}
