//! `echo-setup connection`: the Echo's connections from this PC, over the same
//! routes as Settings on the Echo. The bridge keeps every rule and every secret;
//! a key or an app's secret crosses only in a request body over an adb forward.
mod api;
mod browser;
mod command;
mod input;
mod render;
mod signin;

use crate::{Cancellation, Failure, Result, adb::Adb, cli, setup::InstalledConnection};
use api::Api;
use command::{Add, Command, Invocation};
use echo_contracts::secret::Secret;
use echo_screen_contract::settings_v2::{
    ConfirmUnlink, ConnectionAuthV2, ConnectionOperationV2, ConnectionsV2, SavedConnectionV2, SettingsVersionV2,
};
use render::Screen;
use std::{ffi::OsString, time::Duration};
use tokio::time::Instant;

/// How long taking an unfinished sign-in back may take once the command ended.
const TAKE_BACK: Duration = Duration::from_secs(5);

/// Why a command stopped: a fixed category, or the bridge's own words.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    Failed(Failure),
    Refused(String),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// What a finished command shows.
enum Outcome {
    List(ConnectionsV2),
    One(SavedConnectionV2),
    Removed(String),
}

/// A secret with what it is for.
enum Credential {
    Key(Secret<String>),
    App { client_id: String, secret: Secret<String> },
}

/// One command against the running bridge.
struct Session<'a> {
    echo: &'a InstalledConnection,
    api: Api<'a>,
    cancelled: &'a Cancellation,
    screen: Screen,
}

/// Parse a `connection` command, run it and show its result.
///
/// # Errors
/// Returns a usage error before running adb or reading a secret.
pub async fn run(args: impl Iterator<Item = OsString>) -> Result<i32> {
    let Invocation {
        command,
        options,
        browser,
    } = command::parse(args)?;
    let screen = Screen {
        operation: command.operation(),
        json: options.json,
        browser,
    };
    let cancelled = Cancellation::default();
    let signal = cancelled.clone();
    let interrupt = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal.cancel();
        }
    });
    let result = Box::pin(execute(command, &options, &cancelled, screen)).await;
    interrupt.abort();
    Ok(screen.finish(result))
}

async fn execute(
    command: Command,
    options: &cli::Options,
    cancelled: &Cancellation,
    screen: Screen,
) -> Result<Outcome, Stop> {
    let deadline = Instant::now() + Duration::from_secs(options.timeout_seconds);
    let echo = cancelled.until(bounded(deadline, select(options, deadline))).await?;
    // Only work between a forward's opening and its removal may be cancelled.
    let forward = echo.forward().await?;
    let result = async {
        let pairing = cancelled.until(bounded(deadline, echo.pairing())).await?;
        let api = Api {
            port: forward.screen_port(),
            pairing: &pairing,
            deadline,
        };
        let session = Session {
            echo: &echo,
            api,
            cancelled,
            screen,
        };
        Box::pin(session.act(command)).await
    }
    .await;
    forward.close().await?;
    result
}

async fn select(options: &cli::Options, deadline: Instant) -> Result<InstalledConnection> {
    let mut adb = Adb::discover(options.adb.as_deref())?;
    adb.select_ready(options.serial.as_deref()).await?;
    if adb.installed_owner().await? == cli::InstallPath::Legacy {
        adb.require_legacy().await?;
    }
    InstalledConnection::selected(adb, deadline, None, None).await
}

async fn bounded<T, E: From<Failure>>(deadline: Instant, work: impl Future<Output = Result<T, E>>) -> Result<T, E> {
    tokio::time::timeout_at(deadline, work)
        .await
        .unwrap_or_else(|_| Err(Failure("setup_timeout").into()))
}

impl Session<'_> {
    async fn act(&self, command: Command) -> Result<Outcome, Stop> {
        let state = self.wait(self.api.read()).await?;
        match command {
            Command::List => Ok(Outcome::List(state)),
            Command::Add(add) => self.add(&state, add).await,
            Command::Key { name } => {
                uses(&state, &name, ConnectionAuthV2::Key)?;
                let key = self.credential(None).await?;
                self.store(&name, &key).await
            }
            Command::App { name, client_id } => {
                uses(&state, &name, ConnectionAuthV2::OwnApp)?;
                self.redirect(&state, &name);
                let app = self.credential(Some(client_id)).await?;
                self.store(&name, &app).await
            }
            Command::Signin { name } => {
                let saved = saved(&state, &name)?;
                match (saved.auth, saved.key_set) {
                    (ConnectionAuthV2::Key, _) => return Err(Failure("connection_uses_key").into()),
                    (ConnectionAuthV2::OwnApp, false) => return Err(Failure("connection_app_missing").into()),
                    _ => (),
                }
                self.sign_in(&name, signin::again(&name)).await
            }
            Command::Approval { name, approval } => {
                let operation = ConnectionOperationV2::SetApproval {
                    version: SettingsVersionV2,
                    name: name.clone(),
                    approval,
                };
                let state = self.wait(self.api.operate(&operation)).await?;
                one(&state, &name)
            }
            Command::Remove { name } => {
                let operation = ConnectionOperationV2::Disconnect {
                    version: SettingsVersionV2,
                    name: name.clone(),
                    confirm: ConfirmUnlink,
                };
                self.wait(self.api.operate(&operation)).await?;
                Ok(Outcome::Removed(name))
            }
        }
    }

    async fn add(&self, state: &ConnectionsV2, mut add: Add) -> Result<Outcome, Stop> {
        if saved(state, &add.name).is_ok() {
            return Err(Failure("connection_exists").into());
        }
        let known = state.catalog.iter().find(|entry| entry.name == add.name);
        if known.is_none() && add.url.is_none() {
            return Err(Failure("connection_not_in_catalog").into());
        }
        let client_id = add.client_id.take();
        let auth = add
            .auth
            .or(client_id.is_some().then_some(ConnectionAuthV2::OwnApp))
            .or_else(|| known.and_then(|known| known.auth.first().copied()))
            .unwrap_or(ConnectionAuthV2::Oauth);
        let name = add.name.clone();
        if auth == ConnectionAuthV2::Oauth {
            return self.sign_in(&name, add.connect(auth)).await;
        }
        if auth == ConnectionAuthV2::OwnApp {
            // Also without an id: the user makes the app with this address.
            if add.url.is_none() {
                self.redirect(state, &name);
            }
            if client_id.is_none() {
                return Err(Failure("connection_client_id_required").into());
            }
        }
        let credential = self.credential(client_id).await?;
        if add.url.is_none() {
            return self.store(&name, &credential).await;
        }
        // The Echo takes a new address only with a connect, which then waits
        // for the key or app just as its own page would.
        self.start(&add.connect(auth)).await?;
        let stored = self.store(&name, &credential).await;
        if stored.is_err() {
            self.take_back().await;
        }
        stored
    }

    /// Show the address the user's own app must list, when the bridge gives one.
    fn redirect(&self, state: &ConnectionsV2, name: &str) {
        let service = state.catalog.iter().find(|service| service.name == name);
        if let Some(service) = service {
            self.screen.redirect(service);
        }
    }

    /// Ask for the app's secret when there is a client id, else for a key.
    async fn credential(&self, client_id: Option<String>) -> Result<Credential, Stop> {
        let what = if client_id.is_some() { "Client secret" } else { "Key" };
        let secret = self.wait(async { Ok(input::read(what).await?) }).await?;
        Ok(match client_id {
            Some(client_id) => Credential::App { client_id, secret },
            None => Credential::Key(secret),
        })
    }

    async fn store(&self, name: &str, credential: &Credential) -> Result<Outcome, Stop> {
        let state = match credential {
            Credential::Key(key) => self.wait(self.api.key(name, key)).await?,
            Credential::App { client_id, secret } => self.wait(self.api.app(name, client_id, secret)).await?,
        };
        one(&state, name)
    }

    /// Send a connect. One whose answer was lost may still have started.
    async fn start(&self, connect: &ConnectionOperationV2) -> Result<(), Stop> {
        let started = self.wait(self.api.operate(connect)).await;
        if matches!(started, Err(Stop::Failed(_))) {
            self.take_back().await;
        }
        started.map(drop)
    }

    /// Give up what this command started, also after its deadline or Ctrl+C.
    async fn take_back(&self) {
        let api = Api {
            deadline: Instant::now() + TAKE_BACK,
            ..self.api
        };
        let cancel = ConnectionOperationV2::Cancel {
            version: SettingsVersionV2,
        };
        let _ = api.operate(&cancel).await;
    }

    /// Work that Ctrl+C and the deadline end.
    async fn wait<T>(&self, work: impl Future<Output = Result<T, Stop>>) -> Result<T, Stop> {
        let done = async { Ok(bounded(self.api.deadline, work).await) };
        self.cancelled.until(done).await?
    }
}

fn saved<'a>(state: &'a ConnectionsV2, name: &str) -> Result<&'a SavedConnectionV2> {
    state
        .connections
        .iter()
        .find(|connection| connection.name == name)
        .ok_or(Failure("connection_unknown"))
}

/// Whether `name` is saved and takes this kind of secret.
fn uses(state: &ConnectionsV2, name: &str, auth: ConnectionAuthV2) -> Result<()> {
    if saved(state, name)?.auth == auth {
        Ok(())
    } else {
        Err(Failure("connection_auth_mismatch"))
    }
}

fn one(state: &ConnectionsV2, name: &str) -> Result<Outcome, Stop> {
    Ok(Outcome::One(saved(state, name)?.clone()))
}
