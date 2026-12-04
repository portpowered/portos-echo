//! The model-facing declarations `echo-bridge codex tools --json` prints: the
//! installed Echo configuration's, and Codex's own defaults under the same
//! hosts and exec role, the reference the B2 parity check compares them with.
use super::codex_host;
use crate::Error;
use echo_config::BridgeConfig;

/// The installed Echo configuration the declarations are read under.
const ECHO_CONFIG: &str = include_str!("../../../../examples/bridge.echo.toml");
/// Stands in for the exec token: the reader registers the exec role's
/// environment but never connects to it.
const PREVIEW_TOKEN: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Whose tool switches the declarations are read under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Switches {
    /// The Echo's: what the operator command prints.
    Echo,
    /// Codex's defaults, with the Echo's hosts, services and exec role.
    #[cfg_attr(not(test), allow(dead_code))]
    CodexDefaults,
}

pub(super) async fn declarations(switches: Switches) -> Result<Vec<serde_json::Value>, Error> {
    let private = tempfile::tempdir().map_err(|_| Error::Unavailable)?;
    let home = private.path().canonicalize().map_err(|_| Error::Unavailable)?;
    let echo = BridgeConfig::from_toml_str(ECHO_CONFIG).map_err(|_| Error::Unavailable)?;
    let web_search = echo.codex.web_search;
    let mut config = echo_codex::codex_supervisor::SupervisorConfig::new(home.clone());
    match switches {
        Switches::Echo => codex_host::embedded_restrictions(&mut config, web_search),
        Switches::CodexDefaults => codex_host::embedded_codex_defaults(&mut config, web_search),
    }
    if let Some(exec) = &echo.codex.exec {
        codex_host::lift_shell_switches(&mut config, exec, PREVIEW_TOKEN);
    }
    let exec_cwd = echo.codex.exec.as_ref().and_then(|exec| exec.workspace.to_str());
    // The declaration reader does not submit a turn. Disable provider warmup and
    // auth here as well so initialization cannot use the operator's provider.
    config.config_overrides.extend([
        ("model_provider".into(), "\"declaration_preview\"".into()),
        ("model_providers.declaration_preview".into(),
         r#"{name="Declaration preview",base_url="http://127.0.0.1:1/v1",wire_api="responses",supports_websockets=false,supports_standalone_web_search=true}"#.into()),
    ]);
    let catalog = crate::bridge_voice::default_session_catalog()?;
    let mut settings = echo_codex::ThreadSettings::new(catalog.tools().to_vec())
        .with_web_search(web_search.as_str())
        .with_exec_environment(exec_cwd);
    if switches == Switches::CodexDefaults {
        settings = settings.with_codex_defaults();
    }
    echo_codex_embed::tool_declarations(
        &home,
        (config.config_overrides, config.exec_environment),
        settings,
        echo_config::DEFAULT_DELEGATE_MODEL,
    )
    .await
    .map_err(|_| Error::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The 4.1 table's tools that Codex declares by default and the Echo does
    /// not yet: B2's next change turns them on and empties this list.
    const PENDING: [&str; 12] = [
        "create_goal",
        "followup_task",
        "get_goal",
        "interrupt_agent",
        "list_agents",
        "request_user_input",
        "request_user_input_async",
        "send_message",
        "spawn_agent",
        "update_goal",
        "view_image",
        "wait_agent",
    ];

    /// Every declared tool's name; a namespace contributes its tools' names.
    fn names(declarations: &[serde_json::Value]) -> BTreeSet<String> {
        let tools = declarations.iter().flat_map(|tool| match tool["tools"].as_array() {
            Some(nested) => nested.iter().collect(),
            None => vec![tool],
        });
        tools
            .filter_map(|tool| tool["name"].as_str().or_else(|| tool["type"].as_str()))
            .map(str::to_owned)
            .collect()
    }

    /// The parity assertion (B2): the Echo declares what Codex declares by
    /// default under the same hosts and exec role, short of the pending tools.
    /// Neither declares code mode's `exec` or `wait`: the Echo has no code-mode
    /// host, the one difference from Codex on `x86_64` Linux.
    #[test]
    fn the_echo_declares_codex_defaults_short_of_the_pending_tools() -> Result<(), Error> {
        // As the CLI reads them, on one thread, with a large stack:
        // embedded Codex startup overflows a test thread's in debug builds.
        let read = |switches| {
            std::thread::Builder::new()
                .stack_size(16 * 1024 * 1024)
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|_| Error::Unavailable)?;
                    runtime.block_on(Box::pin(declarations(switches)))
                })
                .map_err(|_| Error::Unavailable)?
                .join()
                .map_err(|_| Error::Unavailable)?
        };
        let echo = names(&read(Switches::Echo)?);
        let codex = names(&read(Switches::CodexDefaults)?);
        let missing: Vec<_> = codex.difference(&echo).map(String::as_str).collect();
        let extra: Vec<_> = echo.difference(&codex).map(String::as_str).collect();
        assert_eq!(
            (missing, extra),
            (PENDING.to_vec(), vec![]),
            "echo={echo:?} codex={codex:?}"
        );
        let shell = ["apply_patch", "exec_command", "write_stdin"];
        assert_eq!(shell.map(|name| echo.contains(name)), [true; 3], "echo={echo:?}");
        assert_eq!(["exec", "wait"].map(|name| codex.contains(name)), [false; 2]);
        Ok(())
    }
}
