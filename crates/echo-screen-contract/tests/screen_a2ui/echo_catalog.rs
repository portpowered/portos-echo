//! The Echo catalog's `Timer`, `CameraView` and `CameraStream`: names, fields and the endpoint a stream takes.
use super::*;

#[test]
fn timer_and_camera_view_in_names() -> Result<(), Box<dyn Error>> {
    let echo = a2ui::ECHO_CATALOG_ID;
    for wire in [
        json!({"id":"timer","component":"Timer","@catalogId":echo,"label":"Pasta","endsAtMs":12345,
            "action":{"event":{"name":"stop"}}}),
        json!({"id":"timer","component":"Timer","@catalogId":echo,"label":{"@path":"/label"},
            "endsAtMs":{"@path":"/deadline"}}),
        json!({"id":"preview","component":"CameraView","@catalogId":echo,"corner":"top_right","size":"medium"}),
    ] {
        let component: Component = round_trip(&wire)?;
        assert!(NAMES.contains(&(component.kind.name(), a2ui::Catalog::Echo)));
        assert_eq!(code(&create(&json!([wire])), MAP), None);
    }
    refused::<Component>(
        json!({"id":"timer","component":"Timer","label":"Pasta"}),
        &["`timer` (Timer)", "missing field `endsAtMs`"],
    );
    refused::<Component>(
        json!({"id":"preview","component":"CameraView","corner":"top_right","size":"medium","url":"/camera/latest.jpg"}),
        &["`preview` (CameraView)", "unknown field `url`"],
    );
    Ok(())
}

fn camera(endpoint: &str) -> ServerMessage {
    create(
        &json!([{"id": "cam", "component": "CameraStream", "@catalogId": a2ui::ECHO_CATALOG_ID,
        "endpoint": endpoint, "label": {"@path": "/label"}}]),
    )
}

#[test]
fn camera_stream_in_names() {
    assert_eq!(NAMES.len(), 24);
    assert_eq!(NAMES.last(), Some(&("CameraStream", a2ui::Catalog::Echo)));
}

#[test]
fn camera_stream_accepts_endpoint_ref() {
    assert_eq!(code(&camera("me/ep/AAAAAAAAAAAAAAAAAAAAAA"), MAP), None);
    assert_eq!(code(&camera(&"e".repeat(256)), MAP), None);
}

#[test]
fn camera_stream_refuses_bad_endpoint() {
    let url = "https://x"; // lint-rules: allow-literal a refused endpoint, never contacted
    for endpoint in ["", "me/ep/A A", "me/ep/A\u{7}", url, "HTTP:x", &"e".repeat(257)] {
        assert_eq!(
            code(&camera(endpoint), MAP),
            Some((Code::Value, "cam".into())),
            "{endpoint:?}"
        );
    }
    let basic = json!([{"id": "cam", "component": "CameraStream", "endpoint": "me/ep/A"}]);
    assert_eq!(code(&create(&basic), MAP), Some((Code::WrongCatalog, "cam".into())));
    refused::<Component>(
        json!({"id": "cam", "component": "CameraStream", "endpoint": "me/ep/A", "url": "x"}),
        &["`cam` (CameraStream)", "unknown field `url`"],
    );
}
