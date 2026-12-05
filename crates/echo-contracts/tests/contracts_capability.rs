//! T0: a capability list outside Port OS's bounds is caught before it is sent,
//! one bound at a time; an `INVALID_REQUEST` pointer is kept only when valid.
use echo_contracts::endpoint::{
    CAPABILITY_PREFIX, Reply,
    capability::{self, Capability, Configuration},
    screen::{
        ComponentDescriptor, Density, ECHO_DISPLAY, Expression, FacialExpressionConfiguration,
        GenerativeUiConfiguration,
    },
};
use serde_json::json;

fn component(name: &'static str) -> ComponentDescriptor {
    ComponentDescriptor {
        name,
        properties: json!({"type":"object"}),
        rendering: "drawn",
    }
}

fn ui() -> GenerativeUiConfiguration {
    GenerativeUiConfiguration {
        catalog_version: "1.0",
        catalog_ids: vec!["urn:synthetic:catalog"],
        max_payload_bytes: 49_152,
        display: ECHO_DISPLAY,
        components: vec![component("Text"), component("Row")],
    }
}

fn faces() -> FacialExpressionConfiguration {
    FacialExpressionConfiguration {
        supported_expressions: Expression::ALL.to_vec(),
    }
}

#[test]
fn each_generative_ui_bound_is_checked() {
    assert!(ui().within_bounds());
    let long: &'static str = "N".repeat(65).leak();
    let large: &'static str = "x".repeat(60_000).leak();
    let breaks: [fn(&mut GenerativeUiConfiguration); 14] = [
        |ui| ui.catalog_version = "1.1",
        |ui| ui.catalog_ids.clear(),
        |ui| ui.catalog_ids = vec!["urn:synthetic:catalog"; 9],
        |ui| ui.max_payload_bytes = 0,
        |ui| ui.max_payload_bytes = 65_537,
        |ui| ui.display.width_px = 0,
        |ui| ui.display.height_dp = 0,
        |ui| ui.display.density = Density { px: 1, dp: 11 },
        |ui| ui.display.safe_area_inset_dp = 480,
        |ui| ui.components.clear(),
        |ui| ui.components = (0..33).map(|_| component("Text")).collect(),
        |ui| ui.components[1].name = "Text",
        |ui| ui.components[1].rendering = " ",
        |ui| ui.components[1].properties = json!({"type":"string"}),
    ];
    for (index, broken) in breaks.iter().enumerate() {
        let mut ui = ui();
        broken(&mut ui);
        assert!(!ui.within_bounds(), "break {index}");
    }
    let mut named = ui();
    named.components[1].name = long;
    assert!(!named.within_bounds(), "a name over 64 characters");
    named.components[1].name = &long[1..];
    assert!(named.within_bounds(), "a name of 64 characters");
    let mut inset = ui();
    inset.display.safe_area_inset_dp = 479;
    assert!(inset.within_bounds(), "an inset under half the width");

    let mut huge = ui();
    huge.components[1].rendering = large;
    assert!(huge.within_bounds(), "the size bound is the whole list's");
    let list = [Capability::new(
        "generative-ui",
        Some(Configuration::GenerativeUi(huge)),
    )];
    assert!(!capability::within_bounds(&list), "over 60000 bytes");
}

#[test]
fn expressions_are_distinct_and_interfaces_listed_once() {
    assert!(faces().within_bounds());
    let mut twice = faces();
    twice.supported_expressions.push(Expression::Happy);
    assert!(!twice.within_bounds());
    let none = FacialExpressionConfiguration {
        supported_expressions: Vec::new(),
    };
    assert!(!none.within_bounds());

    let list = [
        Capability::new("snapshot", None),
        Capability::new("generative-ui", Some(Configuration::GenerativeUi(ui()))),
        Capability::new("facial-expression", Some(Configuration::FacialExpression(faces()))),
    ];
    assert!(capability::within_bounds(&list));
    assert_eq!(
        serde_json::to_value(&list[0]).unwrap(),
        json!({"interface": format!("{CAPABILITY_PREFIX}snapshot"), "version": "1.0"})
    );
    assert_eq!(
        serde_json::to_value(&list[2]).unwrap()["configuration"]["supportedExpressions"][10],
        "NEUTRAL"
    );
    let repeated = [Capability::new("snapshot", None), Capability::new("snapshot", None)];
    assert!(!capability::within_bounds(&repeated));
    let broken = [Capability::new(
        "facial-expression",
        Some(Configuration::FacialExpression(twice)),
    )];
    assert!(!capability::within_bounds(&broken));
}

#[test]
fn an_invalid_request_keeps_only_a_valid_pointer() {
    let code = |field: Option<&str>| serde_json::to_value(Reply::invalid(field.map(str::to_owned))).unwrap();
    assert_eq!(
        code(Some("/a2ui/0/createSurface/components/2/text")),
        json!({"error":{"code":"INVALID_REQUEST","field":"/a2ui/0/createSurface/components/2/text"}})
    );
    let long = format!("/{}", "a".repeat(256));
    for dropped in [None, Some("a2ui"), Some(long.as_str())] {
        assert_eq!(
            code(dropped),
            json!({"error":{"code":"INVALID_REQUEST"}}),
            "{dropped:?}"
        );
    }
}
