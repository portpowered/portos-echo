//! T3 real HTTP; the host stands in for the connections owner.
use super::*;
use echo_screen_contract::settings_v2::{ConnectionsV2, SettingsErrorV2, SettingsVersionV2};
use echo_screen_server::ConnectionsRequest;

const CANCEL: &str = r#"{"version":2,"operation":"cancel"}"#;
const KEY: &str = r#"{"version":2,"key":"SYNTHETIC_VALUE"}"#;
const APP: &str = r#"{"version":2,"client_id":"synthetic-id","client_secret":"SYNTHETIC_VALUE"}"#;

#[tokio::test]
async fn t3_connections_guards_refuse_without_host_admission() -> Result {
    let (mut server, _states, mut inbox) = mounted().await?;
    let addr = server.bound_addr;
    let token = format!("?token={TOKEN}");
    for (method, route, body, limit) in [
        ("POST", "/settings/v2/connections", CANCEL, 1024),
        ("PUT", "/settings/v2/connections/docs/key", KEY, 32_768),
        ("PUT", "/settings/v2/connections/docs/app", APP, 32_768),
    ] {
        let path = format!("{route}{token}");
        let extra = body.replace('}', r#","extra":0}"#);
        let old = body.replace(r#""version":2"#, r#""version":1"#);
        let long = " ".repeat(limit + 1);
        for (target, body, headers, code) in [
            (route, body, JSON, 401),
            (&*path, body, "Origin: http://127.0.0.1:1\r\n", 403),
            (&*path, body, "", 415),
            (&*path, &*extra, JSON, 400),
            (&*path, &*old, JSON, 400),
            (&*path, &*long, JSON, 413),
        ] {
            let answer = request(addr, method, target, body, headers).await?;
            assert_eq!(answer, (code, String::new()), "{method} {target}");
        }
    }
    let answer = request(addr, "GET", "/settings/v2/connections", "", "").await?;
    assert_eq!(answer, (401, String::new()));
    assert!(matches!(inbox.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn t3_connections_requests_reach_the_owner_and_a_revoked_page_does_not() -> Result {
    let (mut server, _states, mut inbox) = mounted().await?;
    let addr = server.bound_addr;
    let host = tokio::spawn(async move {
        let mut seen = Vec::new();
        for _ in 0..4 {
            let request = inbox.recv().await.unwrap();
            assert!(request.is_connections());
            request
                .connections(async |request| match request {
                    ConnectionsRequest::Read => SettingsReply::Connections(ConnectionsV2 {
                        version: SettingsVersionV2,
                        catalog: Vec::new(),
                        connections: Vec::new(),
                        signin: None,
                        message: None,
                    }),
                    other => {
                        seen.push(match other {
                            ConnectionsRequest::Key(name, body) => format!("{name} {}", body.key.into_inner()),
                            ConnectionsRequest::App(name, body) => format!("{name} {}", body.client_id),
                            _ => "operation".into(),
                        });
                        SettingsReply::InvalidV2(SettingsErrorV2 {
                            version: SettingsVersionV2,
                            message: "fixed safe error".into(),
                        })
                    }
                })
                .await;
        }
        (seen, inbox)
    });
    let path = |route: &str| format!("/settings/v2/connections{route}?token={TOKEN}");
    let empty = r#"{"version":2,"catalog":[],"connections":[]}"#;
    assert_eq!(request(addr, "GET", &path(""), "", "").await?, (200, empty.into()));
    let refused = r#"{"version":2,"message":"fixed safe error"}"#;
    for (method, route, body) in [
        ("POST", "", CANCEL),
        ("PUT", "/docs/key", KEY),
        ("PUT", "/docs/app", APP),
    ] {
        assert_eq!(
            request(addr, method, &path(route), body, JSON).await?,
            (422, refused.into())
        );
    }
    let (seen, mut inbox) = host.await?;
    assert_eq!(seen, ["operation", "docs SYNTHETIC_VALUE", "docs synthetic-id"]);

    let target = path("");
    let pending = tokio::spawn(async move { request(addr, "POST", &target, CANCEL, JSON).await });
    let admitted = inbox.recv().await.ok_or("missing host request")?;
    server.revoke_pairing().await?;
    admitted
        .connections(async |_| unreachable!("revoked request executed"))
        .await;
    assert_eq!(pending.await??, (401, String::new()));
    server.shutdown().await?;
    Ok(())
}
