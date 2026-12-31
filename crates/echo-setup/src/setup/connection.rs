//! Read only the installed config and the one screen credential. Never open
//! account, grant or Codex files, and never accept a host path as a device path.
use super::wake::bounded;
use crate::install::{
    api_key::{self, AuthMode},
    bridge_config::BridgeConfig,
};
use crate::{Failure, Result, adb::Adb, cli::Options};
use echo_contracts::secret::Secret;
use tokio::time::Instant;

/// The cleanup budget for settling an account attempt with the device's `stop`: the supervisor's 50 s park
/// acknowledgement deadline (`PARK_ACK` in echo-bridge-install, which an Echo Show 5 at boot load can need), plus
/// 10 s for adb and the account lock.
const ACCOUNT_CLEANUP: std::time::Duration = std::time::Duration::from_secs(60);

/// Device selection is retained across config/pairing reads. Neither private
/// bytes nor the selected identity implement Debug/Display through this owner.
pub struct InstalledConnection {
    pub(super) adb: Adb,
    screen: u16,
    pub(super) deadline: Instant,
    pub(super) account: super::account::AccountOwner,
    launch: Option<String>,
    version: Option<String>,
    /// Installed `live.mode` and `live.credential_file`; never the credential.
    live: (AuthMode, Option<String>),
    /// Codex's loopback listener on the Echo; read only for a connection's sign-in.
    callback: Result<u16>,
    /// A2 signs in from the host, parked, instead of on the Echo screen.
    pub(super) host_signin: bool,
}

impl InstalledConnection {
    /// Read the authored config without loading any referenced credentials.
    /// # Errors
    /// Fixed selection, config, private-file or absolute deadline categories.
    pub async fn read(options: &Options, deadline: Instant) -> Result<Self> {
        bounded(deadline, async {
            let mut adb = Adb::discover(options.adb.as_deref())?;
            adb.select(options.serial.as_deref()).await?;
            Self::selected(adb, deadline, None, None).await
        })
        .await
    }

    pub(crate) async fn selected(
        adb: Adb,
        deadline: Instant,
        launch: Option<String>,
        version: Option<String>,
    ) -> Result<Self> {
        bounded(deadline, async {
            let config = BridgeConfig::parse(private_read(&adb, "setup-config").await?.expose())?;
            let a2 = adb.owner() == crate::cli::InstallPath::A2;
            Ok(Self {
                adb,
                screen: config.screen_port(a2)?,
                deadline,
                account: super::account::AccountOwner::default(),
                launch,
                version,
                live: config.live()?,
                callback: config.callback_port(),
                host_signin: false,
            })
        })
        .await
    }

    /// Sign in to `ChatGPT` from the host (`--host-signin`). By default an A2
    /// bridge is handed to the Echo, whose screen guides the sign-in.
    #[must_use]
    pub fn with_host_signin(mut self, host: bool) -> Self {
        self.host_signin = host;
        self
    }

    /// The installed credential mode; the bridge's own config owns it.
    #[must_use]
    pub fn auth_mode(&self) -> AuthMode {
        self.live.0
    }

    /// The operator's sign-in step for this installed config, numbered for install.
    #[must_use]
    pub(crate) fn sign_in_step(&self, update: bool) -> &'static str {
        sign_in_step(self.live.0, update, self.host_signin)
    }

    /// Deliver a key to the installed `live.credential_file` while stopped.
    /// # Errors
    /// `api_key_mode_required`, `api_key_path_unsupported` or `api_key_install_failed`.
    pub(crate) async fn install_api_key(&self, stage: &str, key: &Secret<String>) -> Result<()> {
        if self.live.0 != AuthMode::ApiKey {
            return Err(Failure("api_key_mode_required"));
        }
        let target = api_key::owned_target(self.live.1.as_deref(), self.adb.owner())?;
        bounded(self.deadline, api_key::deliver(&self.adb, stage, key, target)).await
    }

    pub(super) async fn start(&self) -> Result<()> {
        bounded(self.deadline, async {
            if let Some(command) = &self.launch {
                self.adb.shell(command).await.map_err(|_| Failure("start_failed"))?;
            } else if !self.adb.script("start").await?.0 {
                return Err(Failure("start_failed"));
            }
            if self.adb.owner() == crate::cli::InstallPath::A2 {
                return crate::install::a2::startup(&self.adb, self.expected_version()?, self.deadline).await;
            }
            crate::lifecycle::require_started(&self.adb, self.version.as_deref()).await
        })
        .await
    }

    pub(super) fn expected_version(&self) -> Result<&str> {
        self.version.as_deref().ok_or(Failure("a2_owner_unverified"))
    }

    /// Shell launch supplies no health override, so the bridge uses 16901.
    #[must_use]
    pub fn remote_ports(&self) -> [u16; 2] {
        [self.screen, 16901]
    }

    /// Allocate on the already selected device, even if discovery changes.
    /// # Errors
    /// Fixed forward, cleanup or deadline categories.
    pub async fn forward(&self) -> Result<super::ForwardSession> {
        super::ForwardSession::selected(self.adb.clone(), self.remote_ports(), self.deadline).await
    }

    /// Lead a connection's sign-in from this PC's loopback to the Echo's.
    /// # Errors
    /// `connection_port_in_use`, or the fixed config, forward and deadline categories.
    pub(crate) async fn callback_forward(&self) -> Result<super::CallbackForward> {
        super::CallbackForward::open(self.adb.clone(), self.callback?, self.deadline).await
    }

    /// Drive the existing shell account owner on this same selected device.
    /// Poll concurrently with screen observation to present the public prompt.
    /// The absolute connection deadline also bounds the local adb child. Drop
    /// cancels that child; it does not establish remote command termination.
    /// Cancellation/failure refuses further account commands until
    /// `settle_account` verifies the stopped remote boundary. The guided setup
    /// owner must await that result before claiming terminal cleanup.
    /// # Errors
    /// Fixed account/deadline categories, never account labels or command logs.
    pub async fn account(&self, command: super::AccountCommand) -> Result<()> {
        self.account.run(&self.adb, command, self.deadline).await
    }

    /// Present only authenticated public prompts while awaiting the authored
    /// account completion frame. Returned failures settle ambiguous account
    /// ownership and drain owned forwards before reaching the caller.
    /// Dropping this future cancels local work and releases forwards; the caller
    /// must still call `settle_account` before claiming remote cleanup.
    /// # Errors
    /// Fixed account, observation, presentation or cleanup categories. Cleanup
    /// refusals take priority over the original failure; never raw device bytes.
    pub async fn guide_account(
        &self,
        command: super::AccountCommand,
        now_unix: u64,
        present: impl FnMut(&super::Prompt) -> Result<()>,
    ) -> Result<()> {
        super::account::guide(
            self,
            command,
            self.deadline,
            now_unix,
            present,
            &crate::Cancellation::default(),
        )
        .await
        .map_err(|error| command.context(error))
    }

    pub(super) async fn recover_account(&self) -> Result<()> {
        if self.account.unsettled() {
            let cleanup = Instant::now() + ACCOUNT_CLEANUP;
            self.settle_account(cleanup).await.map_err(|error| {
                if error == Failure("setup_timeout") {
                    Failure("setup_account_unsettled")
                } else {
                    error
                }
            })?;
        }
        Ok(())
    }

    /// Settle an ambiguous/cancelled account attempt through the existing stop
    /// owner on the retained device. This deliberately stops a running bridge.
    /// The shell must acquire its lifecycle lock and prove bridge absence; an
    /// active remote signin, stale lock or unsafe process therefore refuses.
    /// Use a separate bounded cleanup deadline after the setup deadline expires.
    /// Do not start another screen/Codex owner unless this succeeds. A new
    /// connection is not a substitute for settlement of this connection.
    /// # Errors
    /// Fixed busy, unsettled or deadline categories, without dependency output.
    pub async fn settle_account(&self, deadline: Instant) -> Result<()> {
        self.account.settle(&self.adb, deadline).await
    }

    /// Call after the bridge's screen owner creates its pairing file. Absence
    /// is a refusal, never permission to generate/replace a credential here.
    /// # Errors
    /// Fixed private-file, pairing or deadline categories; never file bytes.
    pub async fn pairing(&self) -> Result<Secret<String>> {
        bounded(self.deadline, async {
            let raw = private_read(&self.adb, "setup-pairing").await?;
            let value = raw.expose().trim();
            if value.is_empty() || value.len() > 16_384 || value.chars().any(char::is_control) {
                return Err(Failure("setup_pairing_invalid"));
            }
            Ok(Secret::new(value.to_owned()))
        })
        .await
    }
}

/// `api_key` mode has no `ChatGPT` sign-in, so only Port OS linking remains.
/// Install numbers its steps; update guides one step without a number.
pub(super) fn sign_in_step(mode: AuthMode, update: bool, host_signin: bool) -> &'static str {
    match (mode, update, host_signin) {
        (AuthMode::ApiKey, false, _) => "3. Complete Port OS linking when required.",
        (AuthMode::ApiKey, true, _) => "Complete Port OS linking when required.",
        (AuthMode::Chatgpt, true, _) => {
            "Complete ChatGPT sign-in when the Echo shows it, then Port OS linking when required."
        }
        (AuthMode::Chatgpt, false, true) => "3. Complete ChatGPT sign-in, then Port OS linking when required.",
        (AuthMode::Chatgpt, false, false) => {
            "3. Finish setup on the Echo screen: tap Sign in for ChatGPT and use its code, then link Port OS when asked."
        }
    }
}

/// Read-only projection for status and doctor; any refusal is `unavailable`.
pub(crate) async fn installed_auth_mode(adb: &Adb) -> &'static str {
    match private_read(adb, "setup-config").await {
        Ok(raw) => BridgeConfig::parse(raw.expose())
            .and_then(|config| config.live())
            .map_or("unavailable", |(mode, _)| mode.label()),
        Err(_) => "unavailable",
    }
}

async fn private_read(adb: &Adb, operation: &str) -> Result<Secret<String>> {
    let (success, output) = adb.script(operation).await?;
    if !success {
        return Err(Failure("setup_private_unavailable"));
    }
    Ok(Secret::new(output))
}

pub(crate) async fn screen_ready(adb: &Adb, deadline: Instant) -> Result<()> {
    bounded(deadline, async {
        let pairing = private_read(adb, "setup-pairing").await?;
        if pairing.expose().trim().is_empty() || pairing.expose().trim().chars().any(char::is_control) {
            return Err(Failure("setup_pairing_invalid"));
        }
        let (success, receipt) = adb.script("prepare-screen").await?;
        if success && receipt == "screen ready\n" {
            Ok(())
        } else {
            Err(Failure("screen_setup_failed"))
        }
    })
    .await
}
