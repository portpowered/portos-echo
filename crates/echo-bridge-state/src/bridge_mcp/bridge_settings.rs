//! Offline grant configuration checks precede discovery and store creation.
use crate::Error;
use echo_bridge_core::address::loopback;
use echo_config::{BridgeConfig, McpAuth};
use echo_mcp_auth::{AuthOptions, LinkClient};
use std::{net::SocketAddr, path::Path, time::Duration};

pub struct Settings {
    pub options: AuthOptions<LinkClient>,
    pub ca_pem: Option<Vec<u8>>,
    pub listen: SocketAddr,
    pub pairing_file: std::path::PathBuf,
}

impl Settings {
    /// The grant settings of `config`, `None` without a configured Port OS server.
    ///
    /// # Errors
    /// The server, operator listener or CA file is invalid.
    pub fn configured(config: &BridgeConfig) -> Result<Option<Self>, Error> {
        let Some(server) = config
            .mcp
            .server
            .first()
            .filter(|server| server.auth == McpAuth::PortosDeviceCode)
        else {
            return Ok(None);
        };
        let mcp = &config.mcp;
        let directory = mcp.state_dir.as_ref().ok_or(Error::Input)?;
        outside_repository(directory)?;
        if mcp.scopes.is_empty() || mcp.scopes.iter().any(|s| s.trim().is_empty()) {
            return Err(Error::Input);
        }
        let client = mcp.client_id.clone().map_or_else(
            || LinkClient::Automatic {
                name: mcp.client_name.clone(),
            },
            LinkClient::Explicit,
        );
        let scopes = requested_scopes(&mcp.scopes, &client);
        Ok(Some(Self {
            ca_pem: Self::ca_pem(config)?,
            options: AuthOptions {
                resource_url: server.url.clone(),
                client_id: client,
                scopes,
                storage_dir: directory.clone(),
                request_timeout: Duration::from_secs(5),
            },
            listen: loopback(&mcp.operator_listen.to_string(), true)?,
            pairing_file: config.screen.pairing_token_file.clone(),
        }))
    }

    /// A fresh copy of the grant store options, for reopening the store.
    #[must_use]
    pub fn auth_options(&self) -> AuthOptions<LinkClient> {
        let options = &self.options;
        AuthOptions {
            resource_url: options.resource_url.clone(),
            client_id: options.client_id.clone(),
            scopes: options.scopes.clone(),
            storage_dir: options.storage_dir.clone(),
            request_timeout: options.request_timeout,
        }
    }

    /// The configured CA bundle (`codex.ca_file`), `None` when unset.
    ///
    /// # Errors
    /// The CA file cannot be read.
    pub fn ca_pem(config: &BridgeConfig) -> Result<Option<Vec<u8>>, Error> {
        config
            .codex
            .ca_file
            .as_ref()
            .map(|path| std::fs::read(path).map_err(|_| Error::Input))
            .transpose()
    }
}

/// The bridge's own DCR client registers and requests the configured scopes
/// plus the endpoint REST scopes, so one sign-in covers both audiences. A
/// stored client registered without them is replaced on the next link.
fn requested_scopes(configured: &[String], client: &LinkClient) -> Vec<String> {
    let mut scopes = configured.to_vec();
    if matches!(client, LinkClient::Automatic { .. }) {
        for scope in echo_contracts::endpoint::ENDPOINT_SCOPES {
            if !scopes.iter().any(|known| known == scope) {
                scopes.push(scope.into());
            }
        }
    }
    scopes
}

fn outside_repository(path: &Path) -> Result<(), Error> {
    if path.as_os_str().is_empty() || path.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(Error::Input);
    }
    // Resolve existing ancestors so symlinks cannot place a new child in a checkout.
    let absolute = std::path::absolute(path).map_err(|_| Error::Input)?;
    let existing = absolute.ancestors().find(|p| p.exists()).ok_or(Error::Input)?;
    let resolved = existing.canonicalize().map_err(|_| Error::Input)?;
    if resolved.ancestors().any(|p| p.join(".git").exists()) {
        return Err(Error::Input);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_echo_example_validates_private_portos_projection() {
        let config =
            BridgeConfig::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/bridge.echo.toml")).unwrap();
        assert_eq!(config.mcp.server.len(), 1);
        let server = &config.mcp.server[0];
        assert_eq!(server.name, "portos");
        assert_eq!(server.auth, McpAuth::PortosDeviceCode);
        assert_eq!(server.url, "https://api.portoperatingsystem.com/mcp"); // lint-rules: allow-literal offline example projection, never contacted
        assert_eq!(
            server.allow_tools,
            [
                "control",
                "endpoint_query",
                "endpoint_show",
                "endpoint_manage",
                "group_query",
                "group_manage",
                "guide",
                "subscription_list",
                "subscription_inspect",
                "subscription_cancel",
                "subscription_label_edit"
            ]
        );
        assert_eq!(
            config.mcp.scopes,
            [
                "endpoint:read",
                "endpoint:write",
                "message:send",
                "group:read",
                "group:manage",
                "subscription:read",
                "subscription:write"
            ]
        );
        let private = Path::new("/data/local/echo-bridge/private");
        assert_eq!(config.mcp.state_dir, Some(private.join("portos")));
        assert_eq!(config.screen.pairing_token_file, private.join("screen-pairing.txt"));
        assert_eq!(config.codex.home, Some(private.join("codex-home")));
    }

    #[test]
    fn dcr_client_requests_the_endpoint_scopes_once() {
        let configured = vec!["group:read".to_owned(), "endpoint:read".to_owned()];
        let automatic = LinkClient::Automatic { name: "Echo".into() };
        assert_eq!(
            requested_scopes(&configured, &automatic),
            ["group:read", "endpoint:read", "message:send", "endpoint:write"]
        );
        let explicit = LinkClient::Explicit("operator-client".into());
        assert_eq!(requested_scopes(&configured, &explicit), configured);
    }

    #[test]
    fn mcp_link_store_rejects_checkout_and_traversal_without_creating_files() {
        let temp = tempfile::tempdir().unwrap();
        let checkout = temp.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::write(checkout.join(".git"), "gitdir: inert").unwrap();
        assert_eq!(outside_repository(&checkout.join("new/state")), Err(Error::Input));
        assert_eq!(outside_repository(&temp.path().join("new/../state")), Err(Error::Input));
        assert_eq!(outside_repository(Path::new("")), Err(Error::Input));
        assert_eq!(outside_repository(&temp.path().join("external/state")), Ok(()));
        assert!(!temp.path().join("external").exists());
        assert!(!checkout.join("new").exists());
    }
}
