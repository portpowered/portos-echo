//! The boot state a set holds, and where each item lives on disk. A set keeps
//! each item at a fixed relative key: the files the private directory holds at
//! their relative paths, plus `codex-home/`, `home/`, `connect-tls/` and `connections/`
//! subfolders. Anything else in a set directory, such as an `echo-bridge.bin`, is never read.
use echo_config::{BridgeConfig, LiveMode};
use std::path::{Component, Path, PathBuf};

/// One item of the boot state. Its name is the only thing traces and listings show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Config,
    Launch,
    ScreenPairing,
    PortosGrant,
    ChatgptAuth,
    CodexInstallation,
    LiveCredential,
    Settings,
    Prompts,
    /// Codex's MCP OAuth token store; it appears after the first connect.
    McpCredentials,
    /// The phone-facing TLS pair of the connection callback front.
    ConnectTls,
    /// The connections' stored keys and own apps (`bridge_connections::signin`).
    ConnectionKeys,
}

impl Item {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Launch => "launch",
            Self::ScreenPairing => "screen_pairing",
            Self::PortosGrant => "portos_grant",
            Self::ChatgptAuth => "chatgpt_auth",
            Self::CodexInstallation => "codex_installation",
            Self::LiveCredential => "live_credential",
            Self::Settings => "settings",
            Self::Prompts => "prompts",
            Self::McpCredentials => "mcp_credentials",
            Self::ConnectTls => "connect_tls",
            Self::ConnectionKeys => "connection_keys",
        }
    }

    /// Directory items hold every regular file below their key.
    pub(crate) fn directory(self) -> bool {
        matches!(
            self,
            Self::PortosGrant | Self::Prompts | Self::ConnectTls | Self::ConnectionKeys
        )
    }

    /// The mode a restored live copy gets. Everything is owner-only; the
    /// directories a restore creates are 0700.
    pub(crate) fn live_mode(self) -> u32 {
        if self == Self::Launch { 0o700 } else { 0o600 }
    }
}

pub(crate) struct Entry {
    pub item: Item,
    /// Relative path inside a set, `/`-separated.
    pub key: String,
    pub live: PathBuf,
}

pub(crate) struct Layout {
    pub private: PathBuf,
    pub mode: LiveMode,
    pub codex_home: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub(super) portos: Option<super::portos::Binding>,
}

/// Keys the bridge owns inside the private directory and inside a set. A live
/// file elsewhere in the private directory never takes one of these keys, so
/// `connect-tls` stays here now that it is an item of its own.
const RESERVED: [&str; 9] = [
    "bridge.toml",
    "launch.sh",
    "codex-home",
    "home",
    "last-good",
    "snapshots",
    "bridge.run.lock",
    "connect-tls",
    "connections",
];

impl Layout {
    /// The private directory is the directory that holds the config file.
    pub(crate) fn new(config_path: &Path, config: &BridgeConfig) -> Self {
        let private = private_dir(config_path);
        let mut entries = vec![
            entry(Item::Config, "bridge.toml".into(), config_path.to_path_buf()),
            entry(Item::Launch, "launch.sh".into(), private.join("launch.sh")),
        ];
        let pairing = &config.screen.pairing_token_file;
        entries.push(entry(
            Item::ScreenPairing,
            key(&private, pairing, "screen-pairing.txt"),
            pairing.clone(),
        ));
        if let Some(state) = &config.mcp.state_dir {
            entries.push(entry(Item::PortosGrant, key(&private, state, "portos"), state.clone()));
        }
        if let Some(home) = &config.codex.home {
            entries.push(entry(
                Item::ChatgptAuth,
                "codex-home/auth.json".into(),
                home.join("auth.json"),
            ));
            let installation = home.join("installation_id");
            entries.push(entry(
                Item::CodexInstallation,
                "codex-home/installation_id".into(),
                installation,
            ));
            // Codex keeps connection tokens under CODEX_HOME, which the bridge sets to
            // this home in both live modes (`codex_env::codex_env`).
            entries.push(entry(
                Item::McpCredentials,
                "codex-home/.credentials.json".into(),
                crate::bridge_state::credentials::file(home),
            ));
        }
        if config.live.mode == LiveMode::ApiKey {
            let credential = &config.live.credential_file;
            entries.push(entry(
                Item::LiveCredential,
                key(&private, credential, "live-credential"),
                credential.clone(),
            ));
        }
        if let Some(home) = &config.home {
            entries.push(entry(
                Item::Settings,
                "home/settings.toml".into(),
                home.dir.join("settings.toml"),
            ));
            entries.push(entry(Item::Prompts, "home/prompts".into(), home.dir.join("prompts")));
        }
        for (item, name) in [(Item::ConnectTls, "connect-tls"), (Item::ConnectionKeys, "connections")] {
            entries.push(entry(item, name.into(), private.join(name)));
        }
        Self {
            private,
            mode: config.live.mode,
            codex_home: config.codex.home.clone(),
            entries,
            portos: super::portos::Binding::new(config),
        }
    }

    pub(crate) fn entry(&self, item: Item) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.item == item)
    }

    pub(crate) fn last_good(&self) -> PathBuf {
        self.private.join("last-good")
    }

    pub(crate) fn current(&self) -> PathBuf {
        self.last_good().join("current")
    }

    pub(crate) fn snapshots(&self) -> PathBuf {
        self.private.join("snapshots")
    }

    pub(crate) fn mode_name(&self) -> &'static str {
        match self.mode {
            LiveMode::Chatgpt => "chatgpt",
            LiveMode::ApiKey => "api_key",
        }
    }
}

fn entry(item: Item, key: String, live: PathBuf) -> Entry {
    Entry { item, key, live }
}

pub(crate) fn private_dir(config_path: &Path) -> PathBuf {
    match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

pub(crate) fn lock_path(private: &Path) -> PathBuf {
    private.join("bridge.run.lock")
}

/// The path of `live` relative to the private directory when it lies inside
/// it and does not collide with a key the bridge owns; `fallback` otherwise.
fn key(private: &Path, live: &Path, fallback: &str) -> String {
    let relative = std::path::absolute(private)
        .ok()
        .zip(std::path::absolute(live).ok())
        .and_then(|(private, live)| live.strip_prefix(private).ok().map(Path::to_path_buf));
    let parts: Option<Vec<&str>> = relative.as_deref().and_then(|relative| {
        relative
            .components()
            .map(|part| match part {
                Component::Normal(name) => name.to_str(),
                _ => None,
            })
            .collect()
    });
    match parts {
        Some(parts) if !parts.is_empty() && !RESERVED.contains(&parts[0]) && !parts[0].starts_with('.') => {
            parts.join("/")
        }
        _ => fallback.into(),
    }
}

/// A set holds a `ChatGPT` credential only when nothing in it names an API key.
/// Restore is keyed to the mode: an API-key file is never `ChatGPT` auth.
pub(crate) fn chatgpt_shaped(bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return false;
    };
    let api_mode = value["auth_mode"]
        .as_str()
        .is_some_and(|mode| mode.to_ascii_lowercase().contains("api"));
    value.is_object() && !api_mode && value["OPENAI_API_KEY"].is_null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_tls_is_a_key_the_bridge_owns() {
        let private = Path::new("/private");
        let tls = private.join("connect-tls/cert.pem");
        assert_eq!(key(private, &tls, "fallback"), "fallback");
        assert_eq!(key(private, &private.join("pairing.txt"), "fallback"), "pairing.txt");
    }
}
