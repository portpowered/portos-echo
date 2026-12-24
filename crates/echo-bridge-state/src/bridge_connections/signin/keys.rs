//! Connection keys and the user's own apps: `<private>/connections/<name>.key`
//! and `<name>.app` (client id and secret), 0600, each with one `.previous`.
//! A name holds a key or an app, never both: saving one drops the other.
//!
//! Codex reads each secret from `ECHO_MCP_<NAME>_KEY`, which the bridge sets in
//! the re-exec that also sets `CODEX_HOME`. So a new secret applies from the
//! next settled boundary on, and no secret is written to Codex's config.
use crate::{Error, bridge_state::store_io};
use echo_config::{Connection, ConnectionAuth};
use echo_contracts::secret::Secret;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The directory under the private directory that holds the files.
pub(crate) const DIRECTORY: &str = "connections";
const VARIABLE: (&str, &str) = ("ECHO_MCP_", "_KEY");
/// The contract's limits.
const SECRET_MAX: usize = 4096;
const CLIENT_ID_MAX: usize = 512;

type Environment = Arc<dyn Fn(&str) -> Option<OsString> + Send + Sync>;

/// One connection's stored secret.
pub(crate) enum Stored {
    Key(Secret<String>),
    App {
        client_id: String,
        client_secret: Secret<String>,
    },
}

impl Stored {
    /// Accept a key as typed or pasted: one line of printable text.
    pub(crate) fn key(text: &str) -> Option<Self> {
        printable(text, SECRET_MAX).map(|key| Self::Key(Secret::new(key)))
    }

    pub(crate) fn app(client_id: &str, client_secret: &str) -> Option<Self> {
        Some(Self::App {
            client_id: printable(client_id, CLIENT_ID_MAX)?,
            client_secret: Secret::new(printable(client_secret, SECRET_MAX)?),
        })
    }

    pub(crate) fn auth(&self) -> ConnectionAuth {
        match self {
            Self::Key(_) => ConnectionAuth::Key,
            Self::App { .. } => ConnectionAuth::OwnApp,
        }
    }

    fn secret(&self) -> &str {
        match self {
            Self::Key(key) => key.expose(),
            Self::App { client_secret, .. } => client_secret.expose(),
        }
    }
}

fn printable(text: &str, max: usize) -> Option<String> {
    let text = text.trim();
    let fits = !text.is_empty() && text.len() <= max && text.bytes().all(|byte| byte.is_ascii_graphic());
    fits.then(|| text.to_owned())
}

/// The secrets of one bridge, and the environment Codex sees them in.
#[derive(Clone)]
pub(crate) struct Keys {
    directory: PathBuf,
    environment: Environment,
}

impl Keys {
    pub(crate) fn new(private: &Path) -> Self {
        Self::with_environment(private, Arc::new(|name| std::env::var_os(name)))
    }

    pub(crate) fn with_environment(private: &Path, environment: Environment) -> Self {
        Self {
            directory: private.join(DIRECTORY),
            environment,
        }
    }

    fn path(&self, name: &str, auth: ConnectionAuth) -> PathBuf {
        let kind = if auth == ConnectionAuth::OwnApp { "app" } else { "key" };
        self.directory.join(format!("{name}.{kind}"))
    }

    /// Store one secret, keeping the one it replaces as `.previous`.
    pub(crate) fn save(&self, name: &str, stored: &Stored) -> Result<(), Error> {
        let path = self.path(name, stored.auth());
        let text = match stored {
            Stored::Key(key) => format!("{}\n", key.expose()),
            Stored::App {
                client_id,
                client_secret,
            } => format!("{client_id}\n{}\n", client_secret.expose()),
        };
        let old = store_io::read_file(&path).map_err(|_| Error::Unavailable)?;
        if let Some(old) = old.filter(|old| old != text.as_bytes()) {
            store_io::write_atomic(&previous(&path), &old, 0o600).map_err(|_| Error::Unavailable)?;
        }
        store_io::write_atomic(&path, text.as_bytes(), 0o600).map_err(|_| Error::Unavailable)?;
        let other = match stored.auth() {
            ConnectionAuth::OwnApp => ConnectionAuth::Key,
            _ => ConnectionAuth::OwnApp,
        };
        delete(&self.path(name, other))
    }

    /// Whether a key or an app is stored for `name`.
    pub(crate) fn holds(&self, name: &str) -> bool {
        [ConnectionAuth::Key, ConnectionAuth::OwnApp]
            .into_iter()
            .any(|auth| self.path(name, auth).exists())
    }

    /// Delete a connection's key and app with their previous copies.
    pub(crate) fn remove(&self, name: &str) -> Result<(), Error> {
        delete(&self.path(name, ConnectionAuth::Key))?;
        delete(&self.path(name, ConnectionAuth::OwnApp))
    }

    /// What is stored for `name` under this way of signing in.
    pub(crate) fn read(&self, name: &str, auth: ConnectionAuth) -> Option<Stored> {
        let bytes = store_io::read_file(&self.path(name, auth)).ok()??;
        let text = String::from_utf8(bytes).ok()?;
        match auth {
            ConnectionAuth::Key => Stored::key(&text),
            ConnectionAuth::OwnApp => {
                let (client_id, client_secret) = text.split_once('\n')?;
                Stored::app(client_id, client_secret)
            }
            ConnectionAuth::Oauth => None,
        }
    }

    /// Whether this process, and so Codex, already has the stored secret.
    pub(crate) fn applied(&self, name: &str, stored: &Stored) -> bool {
        (self.environment)(&variable(name)).is_some_and(|value| value == stored.secret())
    }

    /// Every stored secret under its variable's name.
    fn variables(&self) -> Vec<(String, OsString)> {
        let Ok(files) = std::fs::read_dir(&self.directory) else {
            return Vec::new();
        };
        let mut variables: Vec<_> = files
            .filter_map(|file| {
                let file = file.ok()?.file_name().into_string().ok()?;
                let (name, kind) = file.split_once('.')?;
                let auth = match kind {
                    "key" => ConnectionAuth::Key,
                    "app" => ConnectionAuth::OwnApp,
                    _ => return None,
                };
                let stored = self.read(name, auth)?;
                Some((variable(name), stored.secret().into()))
            })
            .collect();
        variables.sort();
        variables
    }
}

fn delete(path: &Path) -> Result<(), Error> {
    for path in [path.to_path_buf(), previous(path)] {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(Error::Unavailable),
            _ => (),
        }
    }
    Ok(())
}

fn previous(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".previous");
    name.into()
}

/// The variable Codex reads this connection's key or app secret from.
pub(crate) fn variable(name: &str) -> String {
    format!("{}{}{}", VARIABLE.0, name.to_ascii_uppercase(), VARIABLE.1)
}

/// What the process environment must hold for the stored connection secrets:
/// a value to set, or `None` for a variable whose connection is gone. The
/// bridge applies it in the re-exec before Codex starts.
#[must_use]
pub fn connection_env(private: &Path) -> Vec<(String, Option<OsString>)> {
    let present = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok());
    changes(Keys::new(private).variables(), present)
}

fn changes(wanted: Vec<(String, OsString)>, present: impl Iterator<Item = String>) -> Vec<(String, Option<OsString>)> {
    let ours = |name: &String| name.starts_with(VARIABLE.0) && name.ends_with(VARIABLE.1);
    let gone: Vec<_> = present
        .filter(|name| ours(name) && !wanted.iter().any(|(wanted, _)| wanted == name))
        .map(|name| (name, None))
        .collect();
    wanted
        .into_iter()
        .map(|(name, value)| (name, Some(value)))
        .chain(gone)
        .collect()
}

/// The secret's variable names, and an own app's client id, in the server's
/// Codex config entry. Never a value of a secret.
pub(crate) fn render(connection: &Connection, keys: Option<&Keys>, entry: &mut serde_json::Value) {
    let variable = variable(&connection.name);
    match connection.auth {
        ConnectionAuth::Oauth => (),
        ConnectionAuth::Key => match &connection.header {
            Some(header) => entry["env_http_headers"] = serde_json::json!({ header: variable }),
            None => entry["bearer_token_env_var"] = variable.into(),
        },
        ConnectionAuth::OwnApp => {
            if let Some(Stored::App { client_id, .. }) =
                keys.and_then(|keys| keys.read(&connection.name, ConnectionAuth::OwnApp))
            {
                entry["oauth"] = serde_json::json!({
                    "client_id": client_id,
                    "client_secret_env_var": variable,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_name_keeps_one_secret_with_one_previous_copy_owner_only() {
        let private = tempfile::tempdir().unwrap();
        let keys = Keys::with_environment(private.path(), Arc::new(|_| Some("SYNTHETIC_TWO".into())));
        for text in ["SYNTHETIC_ZERO", "SYNTHETIC_ONE", " SYNTHETIC_TWO\n"] {
            keys.save("docs", &Stored::key(text).unwrap()).unwrap();
        }
        let directory = private.path().join(DIRECTORY);
        assert_eq!(
            std::fs::read_to_string(directory.join("docs.key")).unwrap(),
            "SYNTHETIC_TWO\n"
        );
        let previous = directory.join("docs.key.previous");
        assert_eq!(std::fs::read_to_string(&previous).unwrap(), "SYNTHETIC_ONE\n");
        assert_eq!(
            (mode(&directory), mode(&directory.join("docs.key")), mode(&previous)),
            (0o700, 0o600, 0o600)
        );
        let stored = keys.read("docs", ConnectionAuth::Key).unwrap();
        assert!(keys.applied("docs", &stored));
        assert!(!keys.applied("docs", &Stored::key("SYNTHETIC_THREE").unwrap()));

        keys.save("docs", &Stored::app("client", "SYNTHETIC_SECRET").unwrap())
            .unwrap();
        assert!(keys.read("docs", ConnectionAuth::Key).is_none());
        assert_eq!(
            keys.variables(),
            [("ECHO_MCP_DOCS_KEY".into(), "SYNTHETIC_SECRET".into())]
        );
        keys.remove("docs").unwrap();
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
    }

    #[test]
    fn a_key_is_one_printable_line_within_the_contract() {
        for text in ["", "  ", "two words", "a\nb", "caf\u{e9}", &"k".repeat(SECRET_MAX + 1)] {
            assert!(Stored::key(text).is_none());
        }
        assert!(Stored::app(&"i".repeat(CLIENT_ID_MAX + 1), "SYNTHETIC_SECRET").is_none());
    }

    /// The re-exec's trigger: a stored secret, or a variable left from a removed one.
    #[test]
    fn the_environment_gains_stored_secrets_and_loses_removed_ones() {
        let wanted = vec![("ECHO_MCP_DOCS_KEY".to_owned(), OsString::from("SYNTHETIC_VALUE"))];
        let present = ["ECHO_MCP_DOCS_KEY", "ECHO_MCP_OLD_KEY", "ECHO_MCP_URL", "PATH"];
        assert_eq!(
            changes(wanted, present.into_iter().map(String::from)),
            [
                ("ECHO_MCP_DOCS_KEY".to_owned(), Some("SYNTHETIC_VALUE".into())),
                ("ECHO_MCP_OLD_KEY".to_owned(), None)
            ]
        );
    }
}
