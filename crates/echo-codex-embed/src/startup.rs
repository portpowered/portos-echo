use codex_app_server_client::{
    EmbeddedNetworkPolicy, EnvironmentManager, InProcessAppServerClient, InProcessClientStartArgs,
    legacy_core::config::ConfigBuilder,
};
use codex_config::{CloudConfigBundleLoader, LoaderOverrides};
use codex_feedback::CodexFeedback;
use codex_protocol::protocol::SessionSource;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_cli::CliConfigOverrides;
use echo_codex::{codex_rpc::RpcError, codex_supervisor::LocalHome};
use std::sync::Arc;

pub(crate) async fn start(
    home: &LocalHome,
    config_overrides: Vec<(String, String)>,
    capacity: usize,
) -> Result<InProcessAppServerClient, RpcError> {
    let cli_overrides = CliConfigOverrides {
        raw_overrides: config_overrides
            .into_iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect(),
    }
    .parse_overrides()
    .map_err(|_| RpcError::Malformed)?;
    let loader_overrides = LoaderOverrides {
        default_cwd: Some(AbsolutePathBuf::from_absolute_path(home.cwd()).map_err(|_| RpcError::Malformed)?),
        ignore_project_config: true,
        ignore_user_and_project_exec_policy_rules: true,
        ..LoaderOverrides::default()
    };
    let mut config = ConfigBuilder::default()
        .codex_home(home.path().to_path_buf())
        .cli_overrides(cli_overrides.clone())
        .loader_overrides(loader_overrides.clone())
        .without_project_context()
        .build()
        .await
        .map_err(|_| RpcError::Malformed)?;
    // Codex materializes a proxy spec for an enabled proxy or managed requirements.
    if config.permissions.network.is_some() {
        return Err(RpcError::Malformed);
    }
    let embedded_network_policy = EmbeddedNetworkPolicy::load(&loader_overrides).await;
    embedded_network_policy.activate(&mut config);
    let environment_manager = Arc::new(EnvironmentManager::without_environments(config.http_client_factory()));
    let state_db = codex_core::init_state_db(&config).await;
    InProcessAppServerClient::start(InProcessClientStartArgs {
        required_human_approval: false,
        arg0_paths: codex_arg0::Arg0DispatchPaths::default(),
        config: Arc::new(config),
        cli_overrides,
        loader_overrides,
        strict_config: false,
        cloud_config_bundle: CloudConfigBundleLoader::default(),
        embedded_network_policy,
        feedback: CodexFeedback::new(),
        log_db: None,
        state_db,
        environment_manager,
        config_warnings: Vec::new(),
        session_source: SessionSource::Cli,
        enable_codex_api_key_env: false,
        client_name: "portos_echo".into(),
        client_version: "0.1.0".into(),
        experimental_api: true,
        mcp_server_openai_form_elicitation: false,
        opt_out_notification_methods: Vec::new(),
        channel_capacity: capacity,
    })
    .await
    .map_err(|_| RpcError::Disconnected)
}
