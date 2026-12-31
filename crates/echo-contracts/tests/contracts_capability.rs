//! T0: a route declaration outside Port OS's bounds is caught before it is
//! sent, one bound at a time; an `INVALID_REQUEST` keeps only a valid pointer, and says what is wrong there.
use echo_contracts::endpoint::{
    CAPABILITY_PREFIX, Reply, Report,
    capability::{self, Configuration, RouteInterface},
    screen::{
        ComponentDescriptor, Components, Density, ECHO_DISPLAY, Expression, FacialExpressionConfiguration,
        GenerativeUiConfiguration, MAX_REASON,
    },
    wire::{self, RouteIdentity},
};
use serde_json::json;

fn component(name: &'static str) -> ComponentDescriptor {
    ComponentDescriptor {
        name,
        properties: json!({"type":"object"}),
        rendering: "drawn",
    }
}

fn components() -> Components {
    Components {
        catalog_version: "1.0",
        catalog_ids: vec!["urn:synthetic:catalog"],
        max_payload_bytes: 49_152,
        display: ECHO_DISPLAY,
        components: vec![component("Text"), component("Row")],
    }
}

fn ui() -> GenerativeUiConfiguration {
    components().configuration()
}

fn faces() -> FacialExpressionConfiguration {
    FacialExpressionConfiguration {
        supported_expressions: Expression::ALL.to_vec(),
    }
}

#[test]
fn each_generative_ui_bound_is_checked() {
    assert!(ui().within_bounds());
    assert_eq!(ui().supported_components, ["Text", "Row"]);
    let breaks: [fn(&mut GenerativeUiConfiguration); 12] = [
        |ui| ui.catalog_version = "1.1",
        |ui| ui.catalog_ids.clear(),
        |ui| ui.catalog_ids = vec!["urn:synthetic:catalog"; 9],
        |ui| ui.max_payload_bytes = 0,
        |ui| ui.max_payload_bytes = 65_537,
        |ui| ui.display.width_px = 0,
        |ui| ui.display.height_dp = 0,
        |ui| ui.display.density = Density { px: 1, dp: 11 },
        |ui| ui.display.safe_area_inset_dp = 480,
        |ui| ui.supported_components.clear(),
        |ui| ui.supported_components = vec!["Text"; 33],
        |ui| ui.supported_components[1] = "Text",
    ];
    for (index, broken) in breaks.iter().enumerate() {
        let mut ui = ui();
        broken(&mut ui);
        assert!(!ui.within_bounds(), "break {index}");
    }
    let long: &'static str = "N".repeat(65).leak();
    let mut named = ui();
    named.supported_components[1] = long;
    assert!(!named.within_bounds(), "a name over 64 characters");
    named.supported_components[1] = &long[1..];
    assert!(named.within_bounds(), "a name of 64 characters");
    let mut inset = ui();
    inset.display.safe_area_inset_dp = 479;
    assert!(inset.within_bounds(), "an inset under half the width");

    assert!(components().within_bounds());
    let mut blank = components();
    blank.components[1].rendering = " ";
    assert!(!blank.within_bounds(), "every descriptor has rendering notes");
    let mut loose = components();
    loose.components[1].properties = json!({"type":"string"});
    assert!(!loose.within_bounds(), "every descriptor is an object schema");
}

#[test]
fn the_declaration_is_one_route_with_its_interfaces_inside_64_kib() {
    let identity = RouteIdentity {
        device_id: "00000000-0000-4000-8000-000000000001",
        device_name: "Hall Echo",
        model: "Echo Show",
    };
    let interfaces = [
        RouteInterface::new("speaker", None),
        RouteInterface::new("generative-ui", Some(Configuration::GenerativeUi(ui()))),
        RouteInterface::new("facial-expression", Some(Configuration::FacialExpression(faces()))),
    ];
    let declaration = wire::declaration(identity, &interfaces);
    assert!(wire::declaration_within_bounds(&declaration, &interfaces));
    let sent = serde_json::to_value(&declaration).unwrap();
    assert_eq!(
        sent["header"],
        json!({"namespace":format!("{CAPABILITY_PREFIX}route-discovery"),"name":"route-discovery-report","version":"1.0"})
    );
    assert_eq!(sent["target"], json!({"type":"ROUTE","value":identity.device_id}));
    assert!(sent.get("context").is_none(), "a declaration answers nothing");
    let route = &sent["payload"]["routes"][0];
    assert_eq!(
        (&route["associatedPluginRouteId"], &route["externalId"]),
        (&json!(identity.device_id), &json!(identity.device_id))
    );
    assert_eq!(
        route["pluginProfileId"], "device",
        "the generic profile implies no interfaces"
    );
    assert_eq!(route["name"], json!({"type":"PLAIN","value":"Hall Echo"}));
    assert_eq!(route["manufacturer"], json!({"type":"PLAIN","value":"Amazon"}));
    assert_eq!(route["ontologicalTypes"], json!(["VOICE_ASSISTANT"]));
    assert_eq!(
        route["interfaces"][0],
        json!({"name":format!("{CAPABILITY_PREFIX}speaker"),"version":"1.0"})
    );
    assert_eq!(
        route["interfaces"][1]["configuration"]["supportedComponents"],
        json!(["Text", "Row"])
    );
    assert!(route["interfaces"][1]["configuration"].get("components").is_none());
}

#[test]
fn a_declaration_over_64_kib_or_with_a_bad_route_id_is_refused() {
    let identity = RouteIdentity {
        device_id: "00000000-0000-4000-8000-000000000001",
        device_name: "Hall Echo",
        model: "Echo Show",
    };
    let mut huge = ui();
    huge.catalog_ids = vec!["urn:synthetic:catalog"; 8];
    huge.supported_components = (0..32).map(|index| &*format!("{index:0>64}").leak()).collect(); // lint-rules: allow-literal a padded format spec, not a host
    let heavy = [RouteInterface::new(
        "generative-ui",
        Some(Configuration::GenerativeUi(huge)),
    )];
    let mut many = heavy.to_vec();
    for index in 0..40 {
        let mut copy = heavy[0].clone();
        copy.name = format!("{}-{index}", copy.name);
        many.push(copy);
    }
    let declaration = wire::declaration(identity, &many);
    assert!(capability::within_bounds(&many));
    assert!(!wire::declaration_within_bounds(&declaration, &many), "over 64 KiB");
    for bad in ["", "-leading", "has space", &"a".repeat(129)] {
        assert!(!wire::valid_route_id(bad), "{bad}");
    }
    assert!(wire::valid_route_id(&"a".repeat(128)));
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
        RouteInterface::new("snapshot", None),
        RouteInterface::new("generative-ui", Some(Configuration::GenerativeUi(ui()))),
        RouteInterface::new("facial-expression", Some(Configuration::FacialExpression(faces()))),
    ];
    assert!(capability::within_bounds(&list));
    assert_eq!(
        serde_json::to_value(&list[0]).unwrap(),
        json!({"name": format!("{CAPABILITY_PREFIX}snapshot"), "version": "1.0"})
    );
    assert_eq!(
        serde_json::to_value(&list[2]).unwrap()["configuration"]["supportedExpressions"][10],
        "NEUTRAL"
    );
    let repeated = [
        RouteInterface::new("snapshot", None),
        RouteInterface::new("snapshot", None),
    ];
    assert!(!capability::within_bounds(&repeated));
    let broken = [RouteInterface::new(
        "facial-expression",
        Some(Configuration::FacialExpression(twice)),
    )];
    assert!(!capability::within_bounds(&broken));
}

#[test]
fn an_invalid_request_dispatches_only_a_valid_pointer() {
    let error = |field: Option<&str>| {
        let report = Report::reply("request-1", Reply::invalid(field.map(str::to_owned)));
        serde_json::to_value(wire::message("synthetic-device", &report)).unwrap()["payload"]["error"].clone()
    };
    let invalid = json!({"type":"INVALID_VALUE","family":"REQUEST_INVALID","code":"INVALID_REQUEST",
        "message":"The command body is invalid; fix the request."});
    let mut pointed = invalid.clone();
    pointed["message"] = json!("/a2ui/0/createSurface/components/2/text");
    assert_eq!(error(Some("/a2ui/0/createSurface/components/2/text")), pointed);
    let long = format!("/{}", "a".repeat(256));
    for dropped in [None, Some("a2ui"), Some(long.as_str())] {
        assert_eq!(error(dropped), invalid, "{dropped:?}");
    }
}

#[test]
fn an_invalid_request_says_where_and_what_is_wrong() {
    let message = |reply| {
        let report = Report::reply("request-1", reply);
        serde_json::to_value(wire::message("synthetic-device", &report)).unwrap()["payload"]["error"]["message"].clone()
    };
    let field = Some("/a2ui/0".to_owned());
    let fixed = wire::dispatch("INVALID_REQUEST").2;
    assert_eq!(message(Reply::invalid(None)), fixed);
    assert_eq!(message(Reply::invalid(field.clone())), "/a2ui/0");
    assert_eq!(
        message(Reply::invalid_because(field.clone(), "missing field `text`")),
        "/a2ui/0: missing field `text`"
    );
    assert_eq!(
        message(Reply::invalid_because(None, " missing field `text` ")),
        "missing field `text`"
    );
    assert_eq!(message(Reply::invalid_because(field, " ")), "/a2ui/0");
    assert_eq!(message(Reply::invalid_because(None, "")), fixed);
    let long = "é".repeat(MAX_REASON + 1);
    assert_eq!(message(Reply::invalid_because(None, &long)), "é".repeat(MAX_REASON));
}
