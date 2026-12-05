//! T3: the paired page's stage reports over real loopback HTTP.
use crate::support::{Result, TOKEN, report, request, server};
use echo_screen_server::{EmotePart, StageEvent, StageLook, StageReport};

const JSON: &str = "Content-Type: application/json\r\n";

async fn stage(addr: std::net::SocketAddr, token: &str, body: &str) -> Result<u16> {
    Ok(
        request(addr, "POST", &format!("/_screen/stage?token={token}"), body, JSON)
            .await?
            .0,
    )
}

fn look(clip: Option<&str>, hidden: bool, display: &str, opacity: u8) -> StageLook {
    StageLook {
        clip: clip.map(Into::into),
        hidden,
        display: display.into(),
        visibility: "visible".into(),
        opacity,
    }
}

/// Reports the server refuses: a clip that is no file name, a state that is
/// no word, free text, an unknown field or event, and looks out of bounds.
const REFUSED: [&str; 12] = [
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":"../pack.json"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":".hidden"}"#,
    r#"{"event":"held","frame":"Emotion","showing":"emotion","clip":null}"#,
    r#"{"event":"held","frame":"","showing":"","clip":null}"#,
    r#"{"event":"failed","frame":"emotion","showing":"emotion","clip":null,"reason":""}"#,
    r#"{"event":"failed","frame":"emotion","showing":"emotion","clip":null,"detail":"a message"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,"text":"hello"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,"mode":"Loop"}"#,
    r#"{"event":"spoke","frame":"emotion","showing":"emotion","clip":null}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,
            "pose":{"hidden":false,"display":"block","visibility":"visible","opacity":101}}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,
            "other":{"clip":"a b","hidden":true,"display":"none","visibility":"visible","opacity":0}}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,
            "face":{"hidden":true,"display":"url(x)","visibility":"visible","opacity":0}}"#,
];

#[tokio::test]
async fn t3_stage_reports_are_paired_content_free_and_bounded() -> Result {
    let (mut server, _tx) = server().await?;
    let addr = server.bound_addr;
    let held = r#"{"event":"held","frame":"emotion","showing":"emotion","clip":"face-angry.webm","at_ms":875,
        "time_ms":890,"ready_state":4,"paused":false,"mode":"loop","from_ms":725,"to_ms":1025,
        "pose":{"hidden":true,"display":"none","visibility":"visible","opacity":100},
        "face":{"clip":"face-angry.webm","hidden":false,"display":"block","visibility":"visible","opacity":100},
        "other":{"clip":"idle.webm","hidden":true,"display":"none","visibility":"visible","opacity":0}}"#;
    assert_eq!(stage(addr, TOKEN, held).await?, 204);
    assert_eq!(
        server.stage_reports.recv().await,
        Some(StageReport {
            event: StageEvent::Held,
            frame: "emotion".into(),
            showing: "emotion".into(),
            clip: Some("face-angry.webm".into()),
            part: None,
            at_ms: Some(875),
            reason: None,
            detail: None,
            mode: Some("loop".into()),
            from_ms: Some(725),
            to_ms: Some(1025),
            time_ms: Some(890),
            ready_state: Some(4),
            paused: Some(false),
            frozen: None,
            centroid_x: None,
            centroid_y: None,
            pose: Some(look(None, true, "none", 100)),
            face: Some(look(Some("face-angry.webm"), false, "block", 100)),
            other: Some(look(Some("idle.webm"), true, "none", 0)),
        })
    );
    let rise = r#"{"event":"requested","frame":"emotion","showing":"emotion","clip":"face-angry.webm","part":"rise"}"#;
    assert_eq!(stage(addr, TOKEN, rise).await?, 204);
    assert_eq!(
        server.stage_reports.recv().await.and_then(|r| r.part),
        Some(EmotePart::Rise)
    );
    let rest = r#"{"event":"revealed","frame":"ready","showing":"idle","clip":null}"#;
    assert_eq!(stage(addr, TOKEN, rest).await?, 204);
    assert_eq!(server.stage_reports.recv().await.map(|r| r.clip), Some(None));
    for refused in REFUSED {
        assert_eq!(stage(addr, TOKEN, refused).await?, 400, "{refused}");
    }
    assert_eq!(stage(addr, "wrong", rest).await?, 401);
    assert!(server.stage_reports.try_recv().is_err());
    for _ in 0..16 {
        assert_eq!(stage(addr, TOKEN, rest).await?, 204);
    }
    assert_eq!(stage(addr, TOKEN, rest).await?, 503);
    report(
        "stage: paired report=204; non-file clip, non-word state, free text, unknown field, bad look=400; unpaired=401; 17th unread=503",
    );
    server.shutdown().await?;
    Ok(())
}
