use super::{BridgeConfig, MINIMAL, overlay};
use echo_config::SettingsOverlay;

#[test]
fn endpoint_overlay_keeps_operator_origins_and_sparse_siblings() {
    let base = BridgeConfig::from_toml_str(&format!(
        "{MINIMAL}\n[portos_endpoint]\ngateway_url='wss://127.0.0.1/devices/{{authLinkId}}'\n\
         api_base='https://127.0.0.1'"
    ))
    .unwrap();
    assert_eq!(base.portos_endpoint.enabled, None);
    assert!(!base.portos_endpoint.remote_mic);
    assert!(!base.portos_endpoint.remote_configuration);
    assert_eq!(base.portos_endpoint.device_name, "Echo Show");

    let saved = overlay("[portos_endpoint]\ndevice_name='Hall Echo'\n[voice]\nsession_listen_enabled=false\n");
    let saved = saved.merge(&overlay("[portos_endpoint]\nenabled=true"));
    let persisted = saved.to_toml_string().unwrap();
    let effective = overlay(&persisted).apply_to(&base).unwrap();
    assert_eq!(effective.portos_endpoint.enabled, Some(true));
    assert_eq!(effective.portos_endpoint.device_name, "Hall Echo");
    assert_eq!(effective.portos_endpoint.gateway_url, base.portos_endpoint.gateway_url);
    assert_eq!(effective.portos_endpoint.api_base, base.portos_endpoint.api_base);
    assert!(!effective.voice.session_listen_enabled);
    assert!(!persisted.contains("gateway_url"));
    assert!(!persisted.contains("api_base"));
}

/// Owner, 2026-12-19: a linked Echo registers as a Port OS device by default.
#[test]
fn an_unset_endpoint_follows_the_port_os_link_and_a_set_value_wins() {
    let unset = BridgeConfig::from_toml_str(MINIMAL).unwrap();
    assert!(!unset.portos_endpoint.enabled_when(false));
    assert!(unset.portos_endpoint.enabled_when(true));
    for value in [false, true] {
        let section = format!("[portos_endpoint]\nenabled={value}");
        let base = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{section}")).unwrap();
        let saved = overlay(&section).apply_to(&unset).unwrap();
        for config in [base, saved] {
            assert_eq!(config.portos_endpoint.enabled, Some(value));
            assert_eq!(config.portos_endpoint.enabled_when(true), value);
            assert_eq!(config.portos_endpoint.enabled_when(false), value);
        }
    }
}

#[test]
fn endpoint_names_use_the_same_bound_and_safe_diagnostic() {
    for (name, valid) in [
        (String::new(), false),
        (" \u{2003}".into(), false),
        ("Hall\\tEcho".into(), false),
        ("界".repeat(65), false),
        ("界".repeat(64), true),
    ] {
        let section = format!("[portos_endpoint]\ndevice_name=\"{name}\"\n");
        let base = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{section}"));
        let settings = SettingsOverlay::from_toml_str(&section);
        if valid {
            let original = BridgeConfig::from_toml_str(MINIMAL).unwrap();
            assert_eq!(base.unwrap().portos_endpoint.device_name, name);
            assert_eq!(
                settings
                    .unwrap()
                    .apply_to(&original)
                    .unwrap()
                    .portos_endpoint
                    .device_name,
                name
            );
        } else {
            let diagnostic = "portos_endpoint.device_name: expected 1 to 64 characters, nonblank and without controls";
            assert_eq!(base.unwrap_err().to_string(), diagnostic);
            assert_eq!(settings.unwrap_err().to_string(), diagnostic);
        }
    }
}

#[test]
fn endpoint_origin_configuration_refuses_unsafe_and_noneditable_values() {
    for (field, value) in [
        ("gateway_url", "ws://127.0.0.1/devices/{authLinkId}"),
        ("gateway_url", "wss://127.0.0.1/{other}/devices/{authLinkId}"),
        ("gateway_url", "wss://127.0.0.1/devices/{authLinkId}?extra"),
        ("gateway_url", "wss://user@127.0.0.1/devices/{authLinkId}"), // lint-rules: allow-literal offline credentials rejection fixture
        ("api_base", "http://127.0.0.1"),
        ("api_base", "https://127.0.0.1#fragment"),
        ("api_base", "https://127.0.0.1/{other}"),
    ] {
        let section = format!("[portos_endpoint]\n{field}='{value}'");
        let error = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{section}")).unwrap_err();
        assert!(error.to_string().starts_with(&format!("portos_endpoint.{field}: ")));
        assert!(!error.to_string().contains(value));
        assert_eq!(
            SettingsOverlay::from_toml_str(&section).unwrap_err().to_string(),
            "portos_endpoint: unknown field"
        );
    }
}

#[test]
fn remote_configuration_requires_operator_opt_in() {
    let section = "[portos_endpoint]\nremote_configuration=true";
    let base = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{section}")).unwrap();
    assert!(base.portos_endpoint.remote_configuration);
    assert!(SettingsOverlay::from_toml_str(section).is_err());
}

#[test]
fn endpoint_remote_capture_capability_is_operator_only() {
    let section = "[portos_endpoint]\nremote_mic=true";
    let base = BridgeConfig::from_toml_str(&format!("{MINIMAL}\n{section}")).unwrap();
    assert!(base.portos_endpoint.remote_mic);
    assert_eq!(
        SettingsOverlay::from_toml_str(section).unwrap_err().to_string(),
        "portos_endpoint: unknown field"
    );
}

#[test]
fn endpoint_gateway_defaults_only_for_the_port_os_api() {
    let base = BridgeConfig::from_toml_str(MINIMAL).unwrap().portos_endpoint;
    assert_eq!(base.gateway_url, None);
    assert_eq!(base.api_base, None);
    let gateway = "wss://devices.portoperatingsystem.com/devices/{authLinkId}"; // lint-rules: allow-literal published default gateway, never dialed
    assert_eq!(echo_config::PORTOS_GATEWAY_URL, gateway);
    assert_eq!(base.gateway_for(echo_config::PORTOS_API_BASE).as_deref(), Some(gateway));
    assert_eq!(
        base.gateway_for("https://api.portoperatingsystem.com/").as_deref(), // lint-rules: allow-literal published API origin, never dialed
        Some(gateway)
    );
    assert_eq!(base.gateway_for("https://127.0.0.1"), None);
    let configured = BridgeConfig::from_toml_str(&format!(
        "{MINIMAL}\n[portos_endpoint]\ngateway_url='wss://127.0.0.1/devices/{{authLinkId}}'"
    ))
    .unwrap()
    .portos_endpoint;
    assert_eq!(
        configured.gateway_for(echo_config::PORTOS_API_BASE).as_deref(),
        Some("wss://127.0.0.1/devices/{authLinkId}")
    );
}
