use super::*;

mod media_peer;
pub(super) use media_peer::Media;

pub(super) fn config(fixture: &Fixture, url: &str) -> echo_config::BridgeConfig {
    let mut config = echo_config::BridgeConfig::load(fixture.directory.path().join("bridge.toml")).unwrap();
    config.audit.log_dir = fixture.directory.path().join("audit");
    config.mcp.server[0].url = url.into();
    config.mcp.server[0].auth = echo_config::McpAuth::None;
    config.mcp.server[0].bearer_file = None;
    config.mcp.server[0].allow_tools = ["test.echo", "test.wait", "test.requires_approval", "ui.show_emotion"]
        .map(String::from)
        .to_vec();
    config
}
