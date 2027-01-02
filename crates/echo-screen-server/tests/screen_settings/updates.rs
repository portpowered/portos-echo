use super::{JSON, Result, TOKEN, mounted, request};
use echo_screen_server::screen_updates::Status;
use tokio::sync::mpsc;

const PATH: &str = "/settings/v1/updates";
const STATUS: &str = r#"{"action":"status"}"#;
const INSTALL: &str = r#"{"action":"install","version":"1.2.3"}"#;

#[tokio::test]
async fn t3_updates_only_accept_paired_same_origin_bounded_commands() -> Result {
    let (mut server, _states, mut inbox) = mounted().await?;
    let addr = server.bound_addr;
    let path = format!("{PATH}?token={TOKEN}");
    let origin = format!("Origin: http://{addr}\r\n"); // lint-rules: allow-literal loopback request fixture
    let headers = format!("{origin}{JSON}");
    for (target, body, fields, code) in [
        (PATH, INSTALL, headers.as_str(), 401),
        (&format!("{PATH}?token=wrong"), INSTALL, &headers, 401),
        (&format!("{path}&token={TOKEN}"), INSTALL, &headers, 401),
        (&format!("{path}&url=other"), INSTALL, &headers, 400),
        (&path, INSTALL, JSON, 403),
        (&path, INSTALL, &format!("{headers}{origin}"), 403),
        (&path, INSTALL, &format!("Origin: http://127.0.0.1:1\r\n{JSON}"), 403),
        (&path, INSTALL, &origin, 415),
        (&path, INSTALL, &format!("{headers}{JSON}"), 415),
        (&path, &" ".repeat(257), &headers, 413),
    ] {
        assert_eq!(
            request(addr, "POST", target, body, fields).await?,
            (code, String::new())
        );
    }
    for body in [
        "[]",
        "{}",
        r#"{"action":"restart"}"#,
        r#"{"action":"install"}"#,
        r#"{"action":"check","url":"https://example.invalid"}"#, // lint-rules: allow-literal loopback request fixture
        r#"{"action":"status","version":null}"#,
        r#"{"action":"install","path":"other","version":"1.2.3"}"#,
        r#"{"action":"install","version":"1.2.3","version":"1.2.4"}"#,
        r#"{"action":"status","action":"check"}"#,
        r#"{"action":"install","version":"../release"}"#,
    ] {
        assert_eq!(
            request(addr, "POST", &path, body, &headers).await?,
            (400, String::new())
        );
    }
    assert_eq!(request(addr, "GET", &path, "", &headers).await?.0, 405);
    let (code, body) = request(addr, "POST", &path, STATUS, &headers).await?;
    assert_eq!(code, 200);
    assert_eq!(serde_json::from_str::<Status>(&body)?.phase, "unsupported");
    assert!(matches!(inbox.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
    server.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn t3_updates_require_a_live_settings_host() -> Result {
    let (mut baseline, _states) = crate::support::server().await?;
    let (mut closed, _frames, inbox) = mounted().await?;
    drop(inbox);
    let path = format!("{PATH}?token={TOKEN}");
    for server in [&mut baseline, &mut closed] {
        let addr = server.bound_addr;
        let headers = format!("Origin: http://{addr}\r\n{JSON}"); // lint-rules: allow-literal loopback request fixture
        assert_eq!(
            request(addr, "POST", &path, INSTALL, &headers).await?,
            (503, String::new())
        );
        server.shutdown().await?;
    }
    Ok(())
}

#[tokio::test]
async fn t3_updates_recheck_pairing_before_dispatching_install() -> Result {
    super::revoke_while_reading(PATH, INSTALL).await
}
