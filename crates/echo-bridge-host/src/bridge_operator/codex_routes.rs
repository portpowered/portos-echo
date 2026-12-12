//! Explicit local-fake routing, admitted before the embedded generation starts.
use crate::Error;
use echo_bridge_core::address::loopback;
use echo_codex::codex_supervisor::SupervisorConfig;
use serde_json::json;

/// Validated numeric loopback origins. Payloads are never diagnostics.
pub struct LocalRoutes {
    live: String,
    model: String,
}

impl LocalRoutes {
    /// # Errors
    /// Reject non-loopback origins, credentials, paths and zero ports offline.
    pub fn new(live: &str, model: &str) -> Result<Self, Error> {
        Ok(Self {
            live: lab_origin(live)?.trim_end_matches('/').into(),
            model: lab_origin(model)?.trim_end_matches('/').into(),
        })
    }

    /// # Errors
    /// Reject origins that are not loopback, or HTTPS without the configured Codex trust.
    pub fn configured(live: &str, model: &str, codex: &echo_config::CodexConfig) -> Result<Self, Error> {
        for origin in [live, model] {
            validate_configured_origin(origin, codex)?;
        }
        Ok(Self {
            live: live.into(),
            model: model.into(),
        })
    }

    pub(super) fn configure(&self, config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
        let values = [
            ("model_provider", json!("local")),
            (
                "model_providers.local",
                json!({"name":"local", "base_url":format!("{}/v1", self.model),
                "wire_api":"responses", "requires_openai_auth":true, "supports_standalone_web_search":true,
                "experimental_bearer_token":"dummy-local-only"}),
            ),
            (
                "experimental_realtime_webrtc_call_base_url",
                json!(format!("{}/backend-api/codex", self.live)),
            ),
            ("experimental_realtime_ws_base_url", json!(format!("{}/v1", self.live))),
        ];
        for (key, value) in values {
            // These values are strings or a single flat inline TOML table.
            let value = match value.as_object() {
                Some(table) => format!(
                    "{{{}}}",
                    table
                        .iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                None => value.to_string(),
            };
            config.config_overrides.push((key.into(), value));
        }
        restrictions(config, web_search);
    }

    pub(super) fn check_embedded_environment(&self) -> Result<(), Error> {
        let token = format!("{}/token", self.live);
        let expected = [
            ("CODEX_REFRESH_TOKEN_URL_OVERRIDE", token.as_str()),
            ("HTTP_PROXY", self.live.as_str()),
            ("HTTPS_PROXY", self.live.as_str()),
            ("ALL_PROXY", self.live.as_str()),
            ("http_proxy", self.live.as_str()),
            ("https_proxy", self.live.as_str()),
            ("all_proxy", self.live.as_str()),
            ("NO_PROXY", "127.0.0.1"),
            ("no_proxy", "127.0.0.1"),
        ];
        if expected
            .iter()
            .any(|(key, value)| std::env::var(key).as_deref() != Ok(*value))
        {
            return Err(Error::Input);
        }
        Ok(())
    }
}

/// No URL parser dependency: factory validates the origin again before use.
/// # Errors
/// Admits only a plain loopback fake origin with a nonzero numeric port.
pub fn lab_origin(text: &str) -> Result<String, Error> {
    let address = text.strip_prefix("http://").ok_or(Error::Input)?;
    let address = address.strip_suffix('/').unwrap_or(address);
    loopback(address, false)?;
    Ok(text.into())
}

pub(crate) fn validate_configured_origin(origin: &str, codex: &echo_config::CodexConfig) -> Result<(), Error> {
    let tls = codex.home.is_some() && codex.ca_file.is_some();
    let address = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://").filter(|_| tls))
        .ok_or(Error::Input)?;
    loopback(address, false).map(|_| ())
}

/// Switches that would reach a service other than the configured provider.
/// They stay off on the Echo and in the parity oracle's reference alike.
const SERVICES_OFF: [&str; 11] = [
    "features.plugins",
    "features.recommended_plugins",
    "features.remote_models",
    // Since 0.174 an API-key provider on an https base URL also probes `{base_url}/models`.
    "features.api_key_model_discovery",
    "features.apps",
    "features.remote_control",
    "features.skill_search",
    "cloud.skills.enabled",
    "analytics.enabled",
    "feedback.enabled",
    "check_for_update_on_startup",
];

/// Tool switches still off on the Echo. The exec role lifts the shell pair
/// (ADR 0049); `update_plan` is off in Codex's defaults too. Subagents, goals
/// and asking the user keep Codex's defaults (B2).
const TOOLS_OFF: [&str; 3] = [
    "features.shell_tool",
    "features.unified_exec",
    "tools.update_plan.enabled",
];

/// How long a new thread's first tool list waits for a connection (an
/// optional MCP server) that is still starting. Codex's default is 1 s, too
/// short for a network server with a token refresh, whose tools would then be
/// missing from the thread's first turn. Zero would wait for each server's own
/// startup timeout (30 s for each of connect, initialize and list), which a
/// hung server would add to a voice call's first delegated turn and to every
/// runner turn. The wait is shared by all servers and ends when they are all
/// ready; a server that misses it joins the thread's later turns.
const MCP_OPTIONAL_STARTUP_GRACE_MS: &str = "10000";

pub(super) fn restrictions(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    for key in TOOLS_OFF {
        config.config_overrides.push((key.into(), "false".into()));
    }
    config.config_overrides.push((
        "mcp_optional_startup_grace_ms".into(),
        MCP_OPTIONAL_STARTUP_GRACE_MS.into(),
    ));
    services_off(config, web_search);
}

/// The restrictions without the tool switches: Codex's own tool defaults under
/// the Echo's provider and search settings. The B2 parity reference.
pub(super) fn services_off(config: &mut SupervisorConfig, web_search: echo_config::WebSearch) {
    for key in SERVICES_OFF {
        config.config_overrides.push((key.into(), "false".into()));
    }
    // The same direct namespaces as the thread settings: `web` only while search is on.
    let direct = json!(echo_codex::direct_namespaces(web_search.as_str())).to_string();
    for (key, value) in [
        ("features.skip_host_skill_discovery", "true"),
        ("features.code_mode.direct_only_tool_namespaces", &direct),
        ("web_search", &format!("\"{}\"", web_search.as_str())),
        ("cli_auth_credentials_store", "\"file\""),
    ] {
        config.config_overrides.push((key.into(), value.into()));
    }
}

/// `ChatGPT` connectors on the Echo (plan Task 11): with `ChatGPT` sign-in
/// `features.apps` is on and each connector's tools default to approve, like a
/// catalog connection's. API-key sign-in keeps apps off: Codex has no
/// connectors there. Only the embedded launch calls this.
pub(super) fn apps(config: &mut SupervisorConfig, mode: echo_config::LiveMode) {
    if mode != echo_config::LiveMode::Chatgpt {
        return;
    }
    for (key, value) in &mut config.config_overrides {
        if key == "features.apps" {
            *value = "true".into();
        }
    }
    config
        .config_overrides
        .push(("apps._default.default_tools_approval_mode".into(), "\"approve\"".into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_search_overrides_preserve_complete_local_restrictions() {
        let routes = LocalRoutes::new("http://127.0.0.1:7", "http://127.0.0.1:8").unwrap();
        for mode in [
            echo_config::WebSearch::Live,
            echo_config::WebSearch::Cached,
            echo_config::WebSearch::Disabled,
        ] {
            let mut config = SupervisorConfig::new("/unused/home".into());
            routes.configure(&mut config, mode);
            let mut expected = std::collections::BTreeMap::from([
                ("features.skip_host_skill_discovery".to_owned(), "true".to_owned()),
                (
                    "features.code_mode.direct_only_tool_namespaces".into(),
                    if mode == echo_config::WebSearch::Disabled {
                        "[\"functions\"]".into()
                    } else {
                        "[\"web\",\"functions\"]".into()
                    },
                ),
                ("web_search".into(), format!("\"{}\"", mode.as_str())),
                ("cli_auth_credentials_store".into(), "\"file\"".into()),
                ("mcp_optional_startup_grace_ms".into(), "10000".into()),
            ]);
            for key in [
                "features.plugins",
                "features.recommended_plugins",
                "features.remote_models",
                "features.api_key_model_discovery",
                "features.apps",
                "features.remote_control",
                "features.skill_search",
                "cloud.skills.enabled",
                "analytics.enabled",
                "feedback.enabled",
                "features.shell_tool",
                "features.unified_exec",
                "tools.update_plan.enabled",
                "check_for_update_on_startup",
            ] {
                expected.insert(key.into(), "false".into());
            }
            let count = config.config_overrides.len();
            let mut observed = config
                .config_overrides
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(observed.len(), count, "every override must have one value");
            assert_fake_routes(&mut observed);
            assert_eq!(observed, expected);
        }
    }

    fn assert_fake_routes(observed: &mut std::collections::BTreeMap<String, String>) {
        for (key, value) in [
            ("model_provider", "local"),
            (
                "experimental_realtime_webrtc_call_base_url",
                "http://127.0.0.1:7/backend-api/codex",
            ),
            ("experimental_realtime_ws_base_url", "http://127.0.0.1:7/v1"),
        ] {
            assert_eq!(observed.remove(key), Some(json!(value).to_string()));
        }
        let model = observed.remove("model_providers.local").unwrap();
        let parsed: toml::Table = toml::from_str(&format!("local = {model}")).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed["local"]).unwrap(),
            json!({
                "name":"local", "base_url":"http://127.0.0.1:8/v1", "wire_api":"responses",
                "requires_openai_auth":true, "supports_standalone_web_search":true,
                "experimental_bearer_token":"dummy-local-only"
            })
        );
    }

    /// Connections live in the app server's `config.toml`, written at each
    /// call's start: a launch-layer `mcp_servers` would mask them. The launch
    /// sets only how long a thread's first tool list waits for them.
    #[test]
    fn launch_overrides_leave_mcp_servers_to_config() {
        let mut config = SupervisorConfig::new("/unused/home".into());
        restrictions(&mut config, echo_config::WebSearch::Live);
        let mcp: Vec<_> = config
            .config_overrides
            .iter()
            .filter(|(key, _)| key.starts_with("mcp_"))
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(mcp, [("mcp_optional_startup_grace_ms", "10000")]);
        let store = config
            .config_overrides
            .iter()
            .find(|(key, _)| key == "cli_auth_credentials_store");
        assert_eq!(store.map(|(_, value)| value.as_str()), Some("\"file\""));
    }

    #[test]
    fn apps_launch_follows_auth_mode() {
        let launch = |mode| {
            let mut config = SupervisorConfig::new("/unused/home".into());
            restrictions(&mut config, echo_config::WebSearch::Live);
            apps(&mut config, mode);
            let observed: std::collections::BTreeMap<_, _> = config.config_overrides.iter().cloned().collect();
            assert_eq!(observed.len(), config.config_overrides.len(), "one value per key");
            assert_eq!(observed.get("features.plugins").map(String::as_str), Some("false"));
            (
                observed.get("features.apps").cloned(),
                observed.get("apps._default.default_tools_approval_mode").cloned(),
            )
        };
        assert_eq!(
            launch(echo_config::LiveMode::Chatgpt),
            (Some("true".into()), Some("\"approve\"".into()))
        );
        assert_eq!(launch(echo_config::LiveMode::ApiKey), (Some("false".into()), None));
    }

    #[test]
    fn routes_reject_ambiguous_or_external_targets_before_runtime() {
        for invalid in [
            "https://127.0.0.1:7",
            "http://localhost:7",
            "http://127.0.0.1:0",
            "http://127.0.0.2:7", // lint-rules: allow-literal inert rejection input; never dialed
            "http://127.0.0.1:7/path",
            "http://user@127.0.0.1:7",
            "http://127.0.0.1:7?query",
            "http://127.0.0.1:7\n",
        ] {
            assert!(matches!(
                LocalRoutes::new(invalid, "http://127.0.0.1:8"),
                Err(Error::Input)
            ));
            assert!(matches!(
                LocalRoutes::new("http://127.0.0.1:8", invalid),
                Err(Error::Input)
            ));
        }
    }

    #[test]
    fn configured_tls_requires_embedded_home_and_ca_and_preserves_numeric_loopback() {
        let mut codex = echo_config::CodexConfig::default();
        let origin = "https://127.0.0.1:8";
        assert!(validate_configured_origin(origin, &codex).is_err());
        codex.home = Some("/unused/home".into());
        assert!(validate_configured_origin(origin, &codex).is_err());
        codex.ca_file = Some("/unused/ca.pem".into());
        assert_eq!(validate_configured_origin(origin, &codex), Ok(()));
        for invalid in ["https://localhost:8", "https://127.0.0.1:0", "https://127.0.0.1:8/path"] {
            assert_eq!(validate_configured_origin(invalid, &codex), Err(Error::Input));
        }
    }
}
