use super::*;

/// The interfaces (all at 1.0) of the Port OS Device plugin's `device`
/// profile, the profile the declaration names (`pluginProfileId`). Port OS
/// refuses the whole declaration with a 400 when any declared interface is
/// outside it (`UNDECLARED_CAPABILITY` / `UNKNOWN_INTERFACE`), so the Echo
/// stops registering at all. Pinned from portos-backend
/// `integrations/portos-plugins/devices/portos-device/plugin.manifest.yaml`;
/// add an interface here only once Port OS's manifest declares it.
const DEVICE_PROFILE: [&str; 11] = [
    "speaker",
    "media-player",
    "snapshot",
    "printer",
    "rtc-session",
    "assistant-session",
    "assistant-configuration",
    "generative-ui",
    "facial-expression",
    "reminders-provider",
    "connectivity",
];

#[tokio::test]
async fn the_declaration_names_only_interfaces_the_port_os_device_profile_admits() {
    let world = world().await;
    let endpoint = echo_config::PortosEndpoint {
        remote_configuration: true,
        ..echo_config::PortosEndpoint::default()
    };
    let (settings, _owner) = crate::bridge_endpoint::settings_service::remote::channel(&endpoint);
    let capabilities = commands::capabilities(&world.screen, settings.as_ref()).await;
    assert!(capabilities.contains(&RouteInterface::new("assistant-configuration", None)));
    assert!(capabilities.contains(&media::interface()));
    for capability in &capabilities {
        let short = capability.name.strip_prefix(CAPABILITY_PREFIX).unwrap();
        assert!(DEVICE_PROFILE.contains(&short), "{short} is outside the device profile");
        assert_eq!(capability.version, "1.0", "{short}");
    }
    let identity = wire::RouteIdentity {
        device_id: "5e1ec7ed-0000-4000-8000-00000000ec40",
        device_name: "Hall Echo",
        model: echo_contracts::endpoint::ECHO_MODEL,
    };
    let declaration = wire::declaration(identity, &capabilities);
    assert!(wire::declaration_within_bounds(&declaration, &capabilities));
    let sent = serde_json::to_value(declaration).unwrap();
    let route = &sent["payload"]["routes"][0];
    assert_eq!(
        (&route["pluginProfileId"], &route["ontologicalTypes"]),
        (&json!("device"), &json!(["VOICE_ASSISTANT"]))
    );
}

#[test]
fn the_configurations_stay_inside_port_os_bounds() {
    let faces = FacialExpressionConfiguration {
        supported_expressions: Expression::ALL.to_vec(),
    };
    for map in [false, true] {
        let components = generative_ui(map);
        // Every catalog component fits: none is dropped for the 32-component bound.
        assert_eq!(components.components.len(), NAMES.len() - usize::from(!map));
        assert_eq!(
            components.components.iter().any(|component| component.name == "Map"),
            map
        );
        assert!(components.within_bounds() && faces.within_bounds());
        let ui = Configuration::GenerativeUi(components.configuration());
        let all = [
            RouteInterface::new(GENERATIVE_UI, Some(ui)),
            RouteInterface::new(FACIAL_EXPRESSION, Some(Configuration::FacialExpression(faces.clone()))),
        ];
        let identity = wire::RouteIdentity {
            device_id: "5e1ec7ed-0000-4000-8000-00000000ec40",
            device_name: "Hall Echo",
            model: echo_contracts::endpoint::ECHO_MODEL,
        };
        assert!(wire::declaration_within_bounds(
            &wire::declaration(identity, &all),
            &all
        ));
    }
}
