//! T1: A2UI 1.0 envelopes, both catalogs and the send-time checks, with no transport.
use echo_screen_contract::a2ui::page::{
    GalleryMoved, Media, MediaReason, MediaState, PageReport, Placed, PlacedAt, Placement, Shape, SlotMiss,
};
use echo_screen_contract::a2ui::validate::{self, Code, Offer};
use echo_screen_contract::a2ui::{self, ClientMessage, Component, ServerMessage, component::NAMES};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error};

const MAP: Offer = Offer { map: true };

fn fixture(name: &str) -> Vec<Value> {
    let path = format!("{}/tests/screen_a2ui/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Numbers compare as f64: the types hold `weight`, `min` and friends as f64.
fn normal(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(items) => Value::Array(items.iter().map(normal).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, value)| (key.clone(), normal(value))).collect()),
        other => other.clone(),
    }
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    wire: &Value,
) -> Result<T, Box<dyn Error>> {
    let typed: T = serde_json::from_value(wire.clone())?;
    let again = serde_json::to_value(&typed)?;
    assert_eq!(normal(&again), normal(wire));
    assert_eq!(serde_json::from_value::<T>(again)?, typed);
    Ok(typed)
}

fn refused<T: DeserializeOwned + std::fmt::Debug>(wire: Value, fragments: &[&str]) {
    let error = serde_json::from_value::<T>(wire)
        .err()
        .map_or_else(String::new, |error| error.to_string());
    for fragment in fragments {
        assert!(error.contains(fragment), "{error:?} missing {fragment:?}");
    }
}

#[test]
fn every_component_of_both_catalogs_round_trips() -> Result<(), Box<dyn Error>> {
    let components = fixture("components");
    let mut seen = BTreeSet::new();
    for wire in &components {
        let component: Component = round_trip(wire)?;
        assert_eq!(Some(component.kind.name()), wire["component"].as_str());
        assert_eq!(Some(component.common.id.as_str()), wire["id"].as_str());
        seen.insert(component.kind.name());
    }
    let names: BTreeSet<_> = NAMES.iter().map(|(name, _)| *name).collect();
    assert_eq!(seen, names);
    assert_eq!(names.len(), 24);
    Ok(())
}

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

/// Long content (MCP connections Task 14): three heading levels and a strong
/// line for unread mail, besides the basic catalog's caption and body.
#[test]
fn text_heading_variants_round_trip() -> Result<(), Box<dyn Error>> {
    for variant in ["h1", "h2", "h3", "strong", "caption", "body"] {
        let wire = json!({"id": "t", "component": "Text", "text": "Plan", "variant": variant});
        let component: Component = round_trip(&wire)?;
        assert_eq!(component.kind.name(), "Text");
        assert_eq!(code(&create(&json!([wire])), MAP), None, "{variant}");
    }
    refused::<Component>(
        json!({"id": "t", "component": "Text", "text": "x", "variant": "h4"}),
        &["`t` (Text)", "unknown variant `h4`"],
    );
    Ok(())
}

#[test]
fn every_envelope_round_trips_with_its_version_first() -> Result<(), Box<dyn Error>> {
    let kinds: Vec<_> = fixture("server")
        .iter()
        .map(|wire| round_trip::<ServerMessage>(wire).map(|message| message.kind()))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        kinds,
        [
            "createSurface",
            "updateComponents",
            "updateDataModel",
            "deleteSurface",
            "callRendererFunction"
        ]
    );
    let kinds: Vec<_> = fixture("client")
        .iter()
        .map(|wire| round_trip::<ClientMessage>(wire).map(|message| message.kind()))
        .collect::<Result<_, _>>()?;
    assert_eq!(kinds, ["action", "rendererFunctionResponse", "error"]);
    let delete = ServerMessage::DeleteSurface(a2ui::DeleteSurface {
        surface_id: "s-9".into(),
    });
    assert_eq!(
        serde_json::to_string(&delete)?,
        r#"{"version":"1.0","deleteSurface":{"surfaceId":"s-9"}}"#
    );
    Ok(())
}

#[test]
fn a_component_outside_both_catalogs_is_refused_by_id() {
    refused::<Component>(
        json!({"id": "spin", "component": "Carousel"}),
        &["`spin`", "Carousel", "neither catalog"],
    );
    refused::<Component>(
        json!({"id": "t", "component": "Text", "text": "x", "color": "red"}),
        &["`t` (Text)", "unknown field `color`"],
    );
    refused::<Component>(json!({"id": "t", "text": "x"}), &["`t`", "missing field `component`"]);
    refused::<Component>(json!({"component": "Text", "text": "x"}), &["string `id`"]);
    refused::<Component>(json!({"id": "t", "component": "Text"}), &["missing field `text`"]);
    refused::<Component>(
        json!({"id": "g", "component": "Gallery", "images": [{"url": "https://x.test/1", "alt": 1}]}), // lint-rules: allow-literal inert URL in a validation fixture, never fetched
        &["`g` (Gallery)", "unknown field `alt`"],
    );
}

#[test]
fn envelopes_refuse_versions_kinds_and_extra_fields() {
    let delete = json!({"surfaceId": "s"});
    refused::<ServerMessage>(json!({"deleteSurface": delete}), &["missing field `version`"]);
    refused::<ServerMessage>(
        json!({"version": "0.9", "deleteSurface": delete}),
        &["unsupported A2UI version"],
    );
    refused::<ServerMessage>(json!({"version": "1.0"}), &["found none"]);
    refused::<ServerMessage>(
        json!({"version": "1.0", "deleteSurface": delete, "createSurface": delete}),
        &["one kind"],
    );
    refused::<ServerMessage>(
        json!({"version": "1.0", "beginRendering": delete}),
        &["unknown A2UI message `beginRendering`"],
    );
    refused::<ServerMessage>(json!({"version": "1.0", "agentFunctionResponse": {}}), &["not used"]);
    refused::<ServerMessage>(
        json!({"version": "1.0", "deleteSurface": {"surfaceId": "s", "x": 1}}),
        &["deleteSurface", "unknown field `x`"],
    );
    refused::<ServerMessage>(
        json!({"version": "1.0", "updateDataModel": {"surfaceId": "s"}}),
        &["missing field `value`"],
    );
    refused::<ClientMessage>(json!({"version": "1.0", "callAgentFunction": {}}), &["refused"]);
}

fn create(components: &Value) -> ServerMessage {
    serde_json::from_value(json!({"version": "1.0", "createSurface": {"surfaceId": "s", "components": components}}))
        .unwrap_or_else(|error| unreachable!("fixture: {error}"))
}

fn code(message: &ServerMessage, offer: Offer) -> Option<(Code, String)> {
    validate::check(message, None, offer)
        .err()
        .map(|invalid| (invalid.code, invalid.at))
}

#[test]
fn image_accepts_local_media_paths() -> Result<(), Box<dyn Error>> {
    let https = "https://example.invalid/image.png"; // lint-rules: allow-literal URL validation fixture, never fetched
    let longest = format!("/media/photos/{}", "a".repeat(128));
    for url in [
        "/camera/latest.jpg",
        "/media/photos/p.jpg",
        "/media/images/example-1_2.png",
        "/media/photos/a",
        &longest,
        https,
    ] {
        let message = create(&json!([{"id":"img","component":"Image","url":url}]));
        assert_eq!(code(&message, MAP), None, "{url:?}");
        let encoded = serde_json::to_value(&message)?;
        assert_eq!(encoded["createSurface"]["components"][0]["url"], url);
    }
    Ok(())
}

#[test]
fn image_refuses_other_local_paths() {
    let longest = format!("/media/photos/{}", "a".repeat(129));
    for url in [
        "/media/photos/../x",
        "/media/x.jpg",
        "/media/photos/",
        "/events",
        "file:///x",
        "//host/x",
        "/media/photos/a/b.jpg",
        "/media/photos/.x",
        "/media/photos/%61.jpg",
        "/media/photos/a.jpg?v=1",
        "/media/photos/a.jpg#part",
        "/media/images/a\n",
        "/media/images/a\\b",
        "/camera/latest.jpg?x=1",
        &longest,
    ] {
        let message = create(&json!([{"id":"img","component":"Image","url":url}]));
        assert_eq!(code(&message, MAP), Some((Code::Url, "img".into())), "{url:?}");
    }
}

#[test]
fn gallery_accepts_local_and_https_images() -> Result<(), Box<dyn Error>> {
    let https = "https://example.invalid/image.png"; // lint-rules: allow-literal URL validation fixture, never fetched
    let gallery = |local| {
        create(
            &json!([{"id":"photos","component":"Gallery","@catalogId":a2ui::ECHO_CATALOG_ID,
        "images":[{"url":local},{"url":https}]}]),
        )
    };
    let message = gallery("/media/images/a.png");
    assert_eq!(code(&message, MAP), None);
    assert_eq!(
        serde_json::to_value(&message)?["createSurface"]["components"][0]["images"],
        json!([{"url":"/media/images/a.png"},{"url":https}])
    );
    assert_eq!(code(&gallery("/events"), MAP), Some((Code::Url, "photos".into())));
    Ok(())
}

#[test]
fn video_still_https_only() {
    let https = "https://example.invalid/content"; // lint-rules: allow-literal URL validation fixture, never fetched
    let video = |url, poster| create(&json!([{"id":"v","component":"Video","url":url,"posterUrl":poster}]));
    assert_eq!(
        code(&video("/media/images/a.mp4", https), MAP),
        Some((Code::Url, "v".into()))
    );
    assert_eq!(
        code(&video(https, "/camera/latest.jpg"), MAP),
        Some((Code::Url, "v".into()))
    );
    assert_eq!(code(&video(https, https), MAP), None);
    let audio = |url| create(&json!([{"id":"a","component":"AudioPlayer","url":url}]));
    assert_eq!(code(&audio("/media/images/a.mp3"), MAP), Some((Code::Url, "a".into())));
    assert_eq!(code(&audio(https), MAP), None);
}

#[test]
fn the_fixture_components_pass_the_send_checks_with_a_map_offered() -> Result<(), Box<dyn Error>> {
    let message = create(&Value::Array(fixture("components")));
    validate::check(&message, None, MAP)?;
    assert_eq!(
        code(&message, Offer { map: false }),
        Some((Code::NotOffered, "route".into()))
    );
    for wire in fixture("server") {
        let message: ServerMessage = serde_json::from_value(wire)?;
        validate::check(&message, Some(a2ui::BASIC_CATALOG_ID), MAP)?;
    }
    Ok(())
}

#[test]
fn send_checks_name_what_they_refuse() {
    let open = json!([{"id": "go", "component": "Button", "child": "t",
        "action": {"functionCall": {"@call": "openUrl", "args": {"url": "https://x.test"}}}}]); // lint-rules: allow-literal inert URL in a validation fixture, never fetched
    assert_eq!(code(&create(&open), MAP), Some((Code::Function, "openUrl".into())));
    let nested = json!([{"id": "t", "component": "Text", "text": {"@call": "formatString", "args": {"value": {"@call": "mystery"}}}}]);
    assert_eq!(code(&create(&nested), MAP), Some((Code::Function, "mystery".into())));
    let stray = json!([{"id": "pics", "component": "Gallery", "images": [{"url": "https://x.test/1"}]}]); // lint-rules: allow-literal inert URL in a validation fixture, never fetched
    assert_eq!(code(&create(&stray), MAP), Some((Code::WrongCatalog, "pics".into())));
    let echo = a2ui::ECHO_CATALOG_ID;
    let text_in_ours = json!([{"id": "t", "component": "Text", "@catalogId": echo, "text": "x"}]);
    assert_eq!(
        code(&create(&text_in_ours), MAP),
        Some((Code::WrongCatalog, "t".into()))
    );
    let plain = json!([{"id": "img", "component": "Image", "url": "http://x.test/1"}]); // lint-rules: allow-literal inert URL in a validation fixture, never fetched
    assert_eq!(code(&create(&plain), MAP), Some((Code::Url, "img".into())));
    let twice = json!([{"id": "a", "component": "Divider"}, {"id": "a", "component": "Divider"}]);
    assert_eq!(code(&create(&twice), MAP), Some((Code::DuplicateId, "a".into())));
    let reserved =
        json!([{"id": "b", "component": "Button", "child": "t", "action": {"event": {"name": "echo.close"}}}]);
    assert_eq!(code(&create(&reserved), MAP), Some((Code::ReservedAction, "b".into())));
    let icon = json!([{"id": "i", "component": "Icon", "name": "rocket"}]);
    assert_eq!(code(&create(&icon), MAP), Some((Code::Value, "i".into())));
    let empty = json!([{"id": "g", "component": "Gallery", "@catalogId": echo, "images": []}]);
    assert_eq!(code(&create(&empty), MAP), Some((Code::Value, "g".into())));
    let video =
        json!([{"id": "v", "component": "WebVideo", "@catalogId": echo, "provider": "youtube", "videoId": "a/b"}]);
    assert_eq!(code(&create(&video), MAP), Some((Code::Value, "v".into())));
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
    for endpoint in ["", "me/ep/A A", "me/ep/A\u{7}", "https://x", "HTTP:x", &"e".repeat(257)] {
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

#[test]
fn send_checks_cover_surfaces_and_function_calls() -> Result<(), Box<dyn Error>> {
    let other: ServerMessage =
        serde_json::from_value(json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "urn:x"}}))?;
    assert_eq!(code(&other, MAP), Some((Code::UnknownCatalog, "urn:x".into())));
    let empty: ServerMessage =
        serde_json::from_value(json!({"version": "1.0", "updateComponents": {"surfaceId": "s", "components": []}}))?;
    assert_eq!(code(&empty, MAP), Some((Code::NoComponents, "s".into())));
    let ours = json!({"version": "1.0", "updateComponents": {"surfaceId": "s",
        "components": [{"id": "g", "component": "Gallery", "images": [{"url": "https://x.test/1"}]}]}}); // lint-rules: allow-literal inert URL in a validation fixture, never fetched
    let ours: ServerMessage = serde_json::from_value(ours)?;
    validate::check(&ours, Some(a2ui::ECHO_CATALOG_ID), MAP)?;
    let unnamed = json!({"version": "1.0", "callRendererFunction": {"functionCallId": "c", "callFunction": {"@call": "gallery.next"}}});
    let unnamed: ServerMessage = serde_json::from_value(unnamed)?;
    assert_eq!(code(&unnamed, MAP), Some((Code::Function, "gallery.next".into())));
    for name in ["surface.scrollDown", "surface.scrollUp"] {
        let scroll = json!({"version": "1.0", "callRendererFunction": {"surfaceId": "s", "functionCallId": "c",
            "callFunction": {"@call": name, "catalogId": a2ui::ECHO_CATALOG_ID}}});
        assert_eq!(code(&serde_json::from_value(scroll)?, MAP), None, "{name}");
    }
    let pointer = json!({"version": "1.0", "updateDataModel": {"surfaceId": "s", "path": "step", "value": 1}});
    assert_eq!(
        code(&serde_json::from_value(pointer)?, MAP),
        Some((Code::Value, "s".into()))
    );
    Ok(())
}

fn report(name: &str, context: &Value) -> ClientMessage {
    serde_json::from_value(json!({"version": "1.0", "action": {"name": name, "surfaceId": "s",
        "sourceComponentId": "pics", "timestamp": "2026-12-03T10:00:00Z", "context": context}}))
    .unwrap_or_else(|error| unreachable!("fixture: {error}"))
}

#[test]
fn page_reports_are_reserved_actions() {
    let read = |message: ClientMessage| match message {
        ClientMessage::Action(action) => PageReport::read(&action),
        _ => None,
    };
    assert_eq!(read(report("next_step", &json!({}))), None);
    assert_eq!(
        read(report("echo.rendered", &json!({}))),
        Some(Ok(PageReport::Rendered(Shape::default())))
    );
    assert_eq!(read(report("echo.close", &json!({}))), Some(Ok(PageReport::Close)));
    assert_eq!(read(report("echo.scroll", &json!({}))), Some(Ok(PageReport::Scroll)));
    assert_eq!(PageReport::Scroll.name(), "echo.scroll");
    let media = PageReport::Media(Media {
        state: MediaState::Paused,
        reason: Some(MediaReason::Listening),
    });
    assert_eq!(
        read(report("echo.media", &json!({"state": "paused", "reason": "listening"}))),
        Some(Ok(media.clone()))
    );
    assert_eq!(
        media.context(),
        json!({"state": "paused", "reason": "listening"})
            .as_object()
            .cloned()
            .unwrap_or_default()
    );
    let moved = PageReport::Gallery(GalleryMoved { index: 3 });
    assert_eq!(read(report("echo.gallery", &json!({"index": 3}))), Some(Ok(moved)));
    for (name, context) in [
        ("echo.gallery", json!({"index": -1})),
        ("echo.close", json!({"x": 1})),
        ("echo.scroll", json!({"by": 1})),
        ("echo.later", json!({})),
    ] {
        assert!(matches!(read(report(name, &context)), Some(Err(_))), "{name}");
    }
}

/// Where a surface sits rides in A2UI's own extension slot (owner 2026-12-05):
/// absent is auto, side, full and auto pass, anything else is refused, and
/// other extension keys are the page's to ignore. The page answers where it
/// put the surface as `echo.placed`.
#[test]
fn placement_rides_in_create_surface_metadata() {
    let with = |metadata: Value| -> ServerMessage {
        serde_json::from_value(json!({"version": "1.0", "createSurface": {"surfaceId": "s",
            "catalogId": a2ui::BASIC_CATALOG_ID, "metadata": metadata}}))
        .unwrap_or_else(|error| unreachable!("fixture: {error}"))
    };
    let placement = |message: &ServerMessage| match message {
        ServerMessage::CreateSurface(create) => Placement::of(create),
        _ => unreachable!("a createSurface"),
    };
    let none = with(json!({}));
    assert_eq!(placement(&none), Ok(Placement::Auto));
    assert_eq!(code(&none, MAP), None);
    for (value, expected) in [
        ("side", Placement::Side),
        ("full", Placement::Full),
        ("auto", Placement::Auto),
    ] {
        let message = with(json!({"extensions": {"echo_placement": value, "other_key": [1]}}));
        assert_eq!(placement(&message), Ok(expected));
        assert_eq!(expected.as_str(), value);
        assert_eq!(code(&message, MAP), None);
    }
    for value in [json!("sideways"), json!(1), json!(null)] {
        let message = with(json!({"extensions": {"echo_placement": value}}));
        assert!(placement(&message).is_err(), "{value}");
        assert_eq!(code(&message, MAP), Some((Code::Value, "echo_placement".into())));
    }
    let read = |context: &Value| match report("echo.placed", context) {
        ClientMessage::Action(action) => PageReport::read(&action),
        _ => None,
    };
    let placed = PageReport::Placed(PlacedAt {
        placement: Placed::Overflow,
        ..PlacedAt::default()
    });
    assert_eq!(read(&json!({"placement": "overflow"})), Some(Ok(placed.clone())));
    assert_eq!(placed.name(), "echo.placed");
    assert_eq!(
        placed.context(),
        json!({"placement": "overflow"})
            .as_object()
            .cloned()
            .unwrap_or_default()
    );
    assert!(matches!(read(&json!({"placement": "left"})), Some(Err(_))));
}

/// `no_slot` says why, with what the page measured, in CSS px (the Echo
/// placed nothing on the side, 2026-12-05); an unknown reason is refused.
#[test]
fn placed_says_why_there_was_no_slot() {
    let read = |context: &Value| match report("echo.placed", context) {
        ClientMessage::Action(action) => PageReport::read(&action),
        _ => None,
    };
    let missed = json!({"placement": "no_slot", "slot_miss": "narrow", "area_w": 960,
        "area_h": 600, "left": 672, "surface_w": 936, "surface_h": 400});
    let Some(Ok(PageReport::Placed(at))) = read(&missed) else {
        unreachable!("a placed report");
    };
    assert_eq!(
        (at.placement, at.slot_miss.map(SlotMiss::as_str), at.left, at.surface_h),
        (Placed::NoSlot, Some("narrow"), Some(672), Some(400))
    );
    assert_eq!(Value::Object(PageReport::Placed(at).context()), missed);
    assert!(matches!(
        read(&json!({"placement": "no_slot", "slot_miss": "tiny"})),
        Some(Err(_))
    ));
}

/// `echo.rendered` says what a surface is made of, structure only; the bridge
/// keeps names and a tree that are nothing but structure.
#[test]
fn rendered_reports_the_shape_and_cleans_it() {
    let sent = json!({"types": {"Column": 4, "Image": 3, "Text": 4}, "tree": "Column(Text,Column(Image,Text)x3)",
        "images": 3, "picture_rows": 3, "dropped_icons": 0});
    let Some(Ok(PageReport::Rendered(shape))) = (match report("echo.rendered", &sent) {
        ClientMessage::Action(action) => PageReport::read(&action),
        _ => None,
    }) else {
        unreachable!("echo.rendered reads as a shape");
    };
    assert_eq!((shape.images, shape.picture_rows, shape.types.len()), (3, 3, 3));
    assert_eq!(
        PageReport::Rendered(shape.clone()).context(),
        sent.as_object().cloned().unwrap_or_default()
    );
    assert_eq!(shape.clone().clean(), shape);
    let dirty: Shape = serde_json::from_value(json!({"types": {"Text": 1, "Noodle bar": 1, "lowercase": 1},
        "tree": "Text(Noodle bar: 5 min)"}))
    .unwrap_or_else(|error| unreachable!("fixture: {error}"));
    let clean = dirty.clean();
    assert_eq!(clean.types.keys().collect::<Vec<_>>(), ["Text"]);
    assert_eq!(clean.tree, "");
}
