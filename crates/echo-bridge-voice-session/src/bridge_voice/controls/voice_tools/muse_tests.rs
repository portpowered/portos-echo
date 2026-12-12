use super::*;
use crate::bridge_muse::{Muse, PAIRING};
use echo_svc_muse::{fake::FakeMuse, import_pairing};

#[tokio::test]
async fn muse_tool_advertised_once_only_while_paired() {
    let root = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../../examples/bridge.example.toml");
    let mut config = BridgeConfig::from_toml_str(text).unwrap();
    config.mcp.server.clear();
    config.audit.log_dir = root.path().join("audit");
    let mut trace = Trace::open(&root.path().join("trace"), "api_key").unwrap();
    let mut screen = Screen::bind(None).await.unwrap();
    assert_catalog(&config, None, &screen, &mut trace, false).await;

    let fake = FakeMuse::start().await.unwrap();
    let directory = root.path().join("muse");
    let unpaired = Arc::new(Muse::start(&directory, Some(fake.roots_pem()), None));
    assert_catalog(&config, Some(unpaired.clone()), &screen, &mut trace, false).await;
    unpaired.stop().await.unwrap();

    import_pairing(&directory.join(PAIRING), &fake.upstream_pairing()).unwrap();
    let muse = Arc::new(Muse::start(&directory, Some(fake.roots_pem()), None));
    assert_catalog(&config, Some(muse.clone()), &screen, &mut trace, true).await;
    muse.unpair();
    assert_catalog(&config, Some(muse.clone()), &screen, &mut trace, false).await;
    muse.stop().await.unwrap();
    screen.close().await.unwrap();
}

async fn assert_catalog(
    config: &BridgeConfig,
    muse: Option<Arc<Muse>>,
    screen: &Screen,
    trace: &mut Trace,
    enabled: bool,
) {
    let mut tools = Tools::new(config, Arc::new(|| 0)).with_muse(muse);
    tools.open(config, screen, trace, None).await.unwrap();
    let catalog = tools.catalog().await.unwrap();
    let names = catalog
        .tools()
        .iter()
        .map(|tool| tool.name.as_str())
        .collect::<Vec<_>>();
    let mut expected = vec![
        "extend_session",
        "end_session",
        "play_audio",
        "stop_audio",
        "upload_file",
    ];
    if enabled {
        expected.push("ask_muse");
        assert_eq!(
            catalog.tools().last().unwrap().input_schema,
            json!({
                "type":"object","additionalProperties":false,"required":["request"],
                "properties":{"request":{"type":"string","minLength":1}}
            })
        );
    }
    assert_eq!(names, expected);
    tools.close().await;
}

#[test]
fn muse_tool_name_is_reserved_even_when_disabled() {
    let mut collision = crate::bridge_muse::tool_spec();
    collision.name = "ask.muse".into();
    assert!(matches!(session_catalog(vec![collision], &[]), Err(Error::Input)));
}
