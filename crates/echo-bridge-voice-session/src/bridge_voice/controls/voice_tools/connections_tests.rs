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
    config.audit.log_dir = root.path().join("audit");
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

#[test]
fn wake_tool_names_and_aliases_are_reserved_even_when_disabled() {
    let specs = cron::runner_specs();
    assert_eq!(
        specs.each_ref().map(|spec| spec.name.as_str()),
        [
            "set_timer",
            "set_schedule",
            "update_wake",
            "list_wakes",
            "cancel_wake",
            "start_loop",
            "stop_loop",
            "watch",
        ]
    );
    for spec in specs {
        assert_eq!(spec.input_schema["additionalProperties"], false);
        for name in [spec.name.clone(), spec.name.replace('_', ".")] {
            let mut collision = spec.clone();
            collision.name = name;
            assert!(matches!(session_catalog(vec![collision], &[]), Err(Error::Input)));
        }
    }
}
