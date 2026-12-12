//! The endpoint's configuration offline: the API origin it derives and the
//! runtime it builds from the Echo's example configuration.
use super::{Runtime, endpoint_api};
use echo_config::BridgeConfig;

#[test]
fn endpoint_api_uses_the_configured_grant_origin_when_omitted() {
    let mut config = BridgeConfig::from_toml_str(include_str!("../../../../examples/bridge.echo.toml")).unwrap();
    config.mcp.server[0].url = "https://api.example.invalid:8443/mcp".into(); // lint-rules: allow-literal offline origin derivation fixture
    assert_eq!(
        endpoint_api(&config).as_deref(),
        Some("https://api.example.invalid:8443") // lint-rules: allow-literal offline origin derivation assertion
    );
    config.portos_endpoint.api_base = Some("https://endpoint.example.invalid".into()); // lint-rules: allow-literal offline origin override fixture
    assert_eq!(
        endpoint_api(&config).as_deref(),
        Some("https://endpoint.example.invalid") // lint-rules: allow-literal offline origin override assertion
    );
    config.portos_endpoint.api_base = None;
    config.mcp.server.clear();
    assert_eq!(endpoint_api(&config), None);
}

#[test]
fn production_runtime_defaults_the_port_os_gateway() {
    let mut config = BridgeConfig::from_toml_str(include_str!("../../../../examples/bridge.echo.toml")).unwrap();
    assert_eq!(endpoint_api(&config).as_deref(), Some(echo_config::PORTOS_API_BASE));
    // The Echo's bundle is absent off the device: the endpoint never runs without its roots.
    assert_eq!(Runtime::configured(&config).err(), Some("ca_unavailable"));
    let directory = tempfile::tempdir().unwrap();
    super::fixture::certificate(directory.path(), false).unwrap();
    config.codex.ca_file = Some(directory.path().join("ca.pem"));
    assert!(Runtime::configured(&config).is_ok());
    std::fs::write(directory.path().join("ca.pem"), "not PEM").unwrap();
    assert_eq!(Runtime::configured(&config).err(), Some("endpoint_api_refused"));
    config.codex.ca_file = None;
    assert!(Runtime::configured(&config).is_ok());
    config.portos_endpoint.api_base = Some("https://endpoint.example.invalid".into()); // lint-rules: allow-literal offline origin override fixture
    assert_eq!(Runtime::configured(&config).err(), Some("no_gateway"));
    config.portos_endpoint.gateway_url = Some("wss://gateway.example.invalid/devices/{authLinkId}".into()); // lint-rules: allow-literal offline gateway override fixture
    assert!(Runtime::configured(&config).is_ok());
}
