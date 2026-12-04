use super::*;
use crate::bridge_connections::tools;
use echo_config::{AgentTools, HomeConfig};

/// With a home the runner sees the six connection tools; without one the
/// saved list has nowhere to live, so none are offered.
#[tokio::test]
async fn runner_catalog_lists_six_connection_tools() {
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    let mut trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let mut screen = Screen::bind(None).await.unwrap();
    for (home, offered) in [(None, false), (Some(root.path().join("home")), true)] {
        config.home = home.map(|dir| HomeConfig {
            dir,
            agent_tools: AgentTools::default(),
        });
        let mut tools = Tools::new(&config, Arc::new(|| 0));
        tools.open(&config, &screen, &mut trace, None).await.unwrap();
        let catalog = tools.catalog().await.unwrap();
        let names: Vec<&str> = catalog.tools().iter().map(|tool| tool.name.as_str()).collect();
        let connection: Vec<&str> = names
            .iter()
            .copied()
            .filter(|name| tools::NAMES.contains(name))
            .collect();
        assert_eq!(
            connection,
            if offered { tools::NAMES.to_vec() } else { Vec::new() },
            "{names:?}"
        );
        tools.close().await;
    }
    screen.close().await.unwrap();
}

#[test]
fn connection_tool_names_are_reserved() {
    let mut collision = tools::specs().swap_remove(1);
    assert_eq!(collision.name, tools::CONNECT);
    collision.name = "connect.service".into();
    assert!(matches!(session_catalog(vec![collision], &[]), Err(Error::Input)));
}
