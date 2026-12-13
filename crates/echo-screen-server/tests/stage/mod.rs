//! T3: the paired page's stage reports over real loopback HTTP.
use crate::support::{Result, TOKEN, report, request, server};
use echo_screen_server::{EmotePart, LAYERS_MAX, StageEvent};
use serde_json::Value;

const JSON: &str = "Content-Type: application/json\r\n";

async fn stage(addr: std::net::SocketAddr, token: &str, body: &str) -> Result<u16> {
    Ok(
        request(addr, "POST", &format!("/_screen/stage?token={token}"), body, JSON)
            .await?
            .0,
    )
}

/// Reports the server refuses: a clip that is no file name, a state that is
/// no word, free text, an unknown field or event, and looks out of bounds.
const REFUSED: [&str; 13] = [
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":"../pack.json"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":".hidden"}"#,
    r#"{"event":"held","frame":"Emotion","showing":"emotion","clip":null}"#,
    r#"{"event":"held","frame":"","showing":"","clip":null}"#,
    r#"{"event":"failed","frame":"emotion","showing":"emotion","clip":null,"reason":""}"#,
    r#"{"event":"failed","frame":"emotion","showing":"emotion","clip":null,"detail":"a message"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,"text":"hello"}"#,
    r#"{"event":"held","frame":"emotion","showing":"emotion","clip":null,"mode":"Loop"}"#,
    r#"{"event":"spoke","frame":"emotion","showing":"emotion","clip":null}"#,
    r#"{"event":"revealed","frame":"emotion","showing":"","clip":null,"emote":"Wave hi"}"#,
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
    // A report reaches the bridge as the page sent it.
    let received = server.stage_reports.recv().await.ok_or("no report")?;
    assert_eq!(received.event, StageEvent::Held);
    assert_eq!(serde_json::to_value(&received)?, serde_json::from_str::<Value>(held)?);
    let rise = r#"{"event":"requested","frame":"emotion","showing":"emotion","clip":"face-angry.webm","part":"rise"}"#;
    assert_eq!(stage(addr, TOKEN, rise).await?, 204);
    assert_eq!(
        server.stage_reports.recv().await.and_then(|r| r.part),
        Some(EmotePart::Rise)
    );
    // A VRM emote's first drawn frame, `at_ms` after the page was asked.
    let emote = r#"{"event":"revealed","frame":"emotion","showing":"","clip":null,"emote":"wave_hello","at_ms":212}"#;
    assert_eq!(stage(addr, TOKEN, emote).await?, 204);
    assert_eq!(
        server.stage_reports.recv().await.and_then(|r| r.emote),
        Some("wave_hello".into())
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
        "stage: paired report=204; emote frame=204; non-file clip, non-word state or emote, free text, unknown field, bad look=400; unpaired=401; 17th unread=503",
    );
    server.shutdown().await?;
    Ok(())
}

fn layer(tag: &str, z: &str) -> String {
    format!(
        r#"{{"tag":"{tag}","name":"pack-stage","file":"idle.webm","z":"{z}","opacity":100,"visibility":"visible","display":"block","x":-4,"y":0,"w":640,"h":400,"paused":false,"time_ms":902}}"#
    )
}

fn layers(probe: &str, layers: &[String]) -> String {
    format!(
        r#"{{"event":"layers","frame":"emotion","showing":"emotion","clip":"face-angry.webm","probe":"{probe}","page_id":4321,"visibility_state":"visible","point_x":320,"point_y":200,"layers":[{}]}}"#,
        layers.join(",")
    )
}

fn many(layer: String, count: usize) -> Vec<String> {
    vec![layer; count]
}

#[tokio::test]
async fn t3_stage_layers_name_what_paints_and_fit_one_trace_row() -> Result {
    let (mut server, _tx) = server().await?;
    let addr = server.bound_addr;
    let point = layers("point", &[layer("video", "auto"), layer("section", "-1")]);
    assert_eq!(stage(addr, TOKEN, &point).await?, 204);
    let received = server.stage_reports.recv().await.ok_or("no report")?;
    assert_eq!(received.event, StageEvent::Layers);
    assert_eq!(serde_json::to_value(&received)?, serde_json::from_str::<Value>(&point)?);
    let full = layers("media", &many(layer("img", "2"), LAYERS_MAX));
    assert_eq!(stage(addr, TOKEN, &full).await?, 204);
    // Too many, a tag or z-index that is no keyword, free text in a name, a
    // pixel out of bounds, and a row too long for the trace.
    let long = layer("video", "auto").replace("pack-stage", &"a".repeat(48));
    for refused in [
        layers("media", &many(layer("img", "2"), LAYERS_MAX + 1)),
        layers("point", &[layer("Video", "auto")]),
        layers("point", &[layer("video", "1px")]),
        layers("point", &[layer("video", "auto").replace("pack-stage", "a b")]),
        layers("point", &[layer("video", "auto").replace("\"x\":-4", "\"x\":100001")]),
        layers("Point", &[layer("video", "auto")]),
        layers("media", &many(long, LAYERS_MAX)),
    ] {
        assert_eq!(stage(addr, TOKEN, &refused).await?, 400, "{refused}");
    }
    report("stage layers: point and media reports=204; 17 layers, bad tag/z/name/pixel/probe, row over 3584 bytes=400");
    server.shutdown().await?;
    Ok(())
}
