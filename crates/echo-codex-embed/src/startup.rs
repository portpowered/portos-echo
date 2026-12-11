use codex_app_server_client::{
    EmbeddedNetworkPolicy, EnvironmentManager, InProcessAppServerClient, InProcessClientStartArgs,
    legacy_core::config::ConfigBuilder,
};
use codex_config::{CloudConfigBundleLoader, LoaderOverrides};
use codex_exec_server::RemoteEnvironmentOptions;
use codex_feedback::CodexFeedback;
use codex_protocol::protocol::SessionSource;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_cli::CliConfigOverrides;
use echo_codex::{codex_rpc::RpcError, codex_supervisor::ExecEnvironment};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

pub(crate) async fn start(
    home: &Path,
    cwd: &Path,
    (config_overrides, exec): (Vec<(String, String)>, Option<ExecEnvironment>),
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
        default_cwd: Some(AbsolutePathBuf::from_absolute_path(cwd).map_err(|_| RpcError::Malformed)?),
        ignore_project_config: true,
        ignore_user_and_project_exec_policy_rules: true,
        ..LoaderOverrides::default()
    };
    let mut config = ConfigBuilder::default()
        .codex_home(home.to_path_buf())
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
    let environment_manager = EnvironmentManager::without_environments(config.http_client_factory());
    if let Some(exec) = exec {
        register_exec(&environment_manager, exec)?;
    }
    let environment_manager = Arc::new(environment_manager);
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

/// The exec role's loopback exec-server, the one environment a thread may select.
pub(crate) fn register_exec(manager: &EnvironmentManager, exec: ExecEnvironment) -> Result<(), RpcError> {
    let options = RemoteEnvironmentOptions {
        exec_server_url: exec.url,
        connect_timeout: Some(Duration::from_secs(5)),
        http_headers: HashMap::from([("Authorization".to_owned(), format!("Bearer {}", exec.bearer.expose()))]),
    };
    manager
        .upsert_environment_with_options(
            echo_codex::EXEC_ENVIRONMENT_ID.to_owned(),
            options,
            codex_config::ScopedSkillsConfig::default(),
        )
        .map_err(|_| RpcError::Malformed)
}
