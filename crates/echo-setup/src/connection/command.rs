//! The `connection` arguments, parsed before any external effect. A secret has
//! no argument: `--client-id` is public, and a key or an app's secret is asked for.
use crate::{Failure, Result, cli};
use echo_screen_contract::settings_v2::{ConnectionApprovalV2, ConnectionAuthV2, ConnectionOperationV2};
use std::ffi::OsString;

const USAGE: Failure = Failure("usage");

pub(super) enum Command {
    List,
    Add(Add),
    Key {
        name: String,
    },
    App {
        name: String,
        client_id: String,
    },
    Signin {
        name: String,
    },
    Approval {
        name: String,
        approval: ConnectionApprovalV2,
    },
    Remove {
        name: String,
    },
}

/// A service to add: one the Echo knows by name, or a server at `url`.
pub(super) struct Add {
    pub(super) name: String,
    pub(super) url: Option<String>,
    /// Absent takes the service's preferred way.
    pub(super) auth: Option<ConnectionAuthV2>,
    pub(super) header: Option<String>,
    pub(super) client_id: Option<String>,
}

impl Add {
    /// The request that adds this service, or signs it in, on the Echo.
    pub(super) fn connect(self, auth: ConnectionAuthV2) -> ConnectionOperationV2 {
        ConnectionOperationV2::Connect {
            version: echo_screen_contract::settings_v2::SettingsVersionV2,
            name: self.name,
            url: self.url,
            auth: Some(auth),
            header: self.header,
        }
    }
}

impl Command {
    pub(super) fn operation(&self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Add(_) => "add",
            Self::Key { .. } => "key",
            Self::App { .. } => "app",
            Self::Signin { .. } => "signin",
            Self::Approval { .. } => "approval",
            Self::Remove { .. } => "remove",
        }
    }
}

pub(super) struct Invocation {
    pub(super) command: Command,
    pub(super) options: cli::Options,
    /// `--no-browser` prints the sign-in page's address only.
    pub(super) browser: bool,
}

/// The arguments as given; which of them a command takes is checked after.
#[derive(Default)]
struct Given {
    words: Vec<String>,
    name: Option<String>,
    auth: Option<ConnectionAuthV2>,
    header: Option<String>,
    client_id: Option<String>,
    no_browser: bool,
    common: Vec<OsString>,
}

pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Invocation> {
    let mut given = read(args)?;
    let operation = if given.words.is_empty() {
        return Err(USAGE);
    } else {
        given.words.remove(0)
    };
    let command = match (operation.as_str(), given.words.len()) {
        ("list", 0) => Command::List,
        ("add", 1) => Command::Add(added(&mut given)?),
        ("key", 1) => Command::Key {
            name: given.connection()?,
        },
        ("app", 1) => Command::App {
            name: given.connection()?,
            client_id: given.client_id.take().ok_or(USAGE)?,
        },
        ("signin", 1) => Command::Signin {
            name: given.connection()?,
        },
        ("approval", 2) => Command::Approval {
            approval: match given.words.pop().as_deref() {
                Some("approve") => ConnectionApprovalV2::Approve,
                Some("read-only") => ConnectionApprovalV2::ReadOnly,
                _ => return Err(USAGE),
            },
            name: given.connection()?,
        },
        ("remove", 1) => Command::Remove {
            name: given.connection()?,
        },
        _ => return Err(USAGE),
    };
    let signs_in = matches!(command, Command::Add(_) | Command::Signin { .. });
    if given.name.is_some()
        || given.auth.is_some()
        || given.header.is_some()
        || given.client_id.is_some()
        || (given.no_browser && !signs_in)
    {
        return Err(USAGE);
    }
    Ok(Invocation {
        command,
        options: cli::Options::parse(given.common)?,
        browser: !given.no_browser,
    })
}

fn read(mut args: impl Iterator<Item = OsString>) -> Result<Given> {
    let mut given = Given {
        common: vec!["connection".into()],
        ..Given::default()
    };
    while let Some(arg) = args.next() {
        match arg.to_str().ok_or(USAGE)? {
            "--json" => given.common.push(arg),
            "--adb" | "--serial" | "--timeout-seconds" => given.common.extend([arg, args.next().ok_or(USAGE)?]),
            "--no-browser" if !given.no_browser => given.no_browser = true,
            "--name" => once(&mut given.name, text(args.next())?)?,
            "--header" => once(&mut given.header, text(args.next())?)?,
            "--client-id" => once(&mut given.client_id, text(args.next())?)?,
            "--auth" => {
                let auth = match text(args.next())?.as_str() {
                    "oauth" => ConnectionAuthV2::Oauth,
                    "own-app" => ConnectionAuthV2::OwnApp,
                    "key" => ConnectionAuthV2::Key,
                    _ => return Err(USAGE),
                };
                once(&mut given.auth, auth)?;
            }
            flag if flag.starts_with('-') => return Err(USAGE),
            word => given.words.push(word.to_owned()),
        }
    }
    let client_id = |id: &String| id.len() <= 512 && id.bytes().all(|byte| byte.is_ascii_graphic());
    let header =
        |header: &String| header.len() <= 64 && header.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if given.client_id.as_ref().is_some_and(|id| !client_id(id))
        || given.header.as_ref().is_some_and(|name| !header(name))
    {
        return Err(USAGE);
    }
    Ok(given)
}

fn once<T>(slot: &mut Option<T>, value: T) -> Result<()> {
    slot.replace(value).map_or(Ok(()), |_| Err(USAGE))
}

fn text(value: Option<OsString>) -> Result<String> {
    value
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty() && !value.starts_with("--"))
        .ok_or(USAGE)
}

fn added(given: &mut Given) -> Result<Add> {
    let service = given.words.pop().ok_or(USAGE)?;
    let (name, url) = if service.contains("://") {
        let https = reqwest::Url::parse(&service)
            .is_ok_and(|url| url.scheme() == "https" && url.username().is_empty() && url.password().is_none());
        // The address goes on the Echo's list, so it must not carry a secret.
        if !https || service.len() > 512 {
            return Err(USAGE);
        }
        (given.name.take().ok_or(USAGE)?, Some(service))
    } else {
        (service, None)
    };
    // An own app is its id and secret; the id belongs to nothing else.
    if given
        .auth
        .is_some_and(|auth| (auth == ConnectionAuthV2::OwnApp) != given.client_id.is_some())
    {
        return Err(USAGE);
    }
    // Only a server added by address can want its key in another header.
    if given.header.is_some() && (url.is_none() || given.auth != Some(ConnectionAuthV2::Key)) {
        return Err(USAGE);
    }
    Ok(Add {
        name: valid(name)?,
        url,
        auth: given.auth.take(),
        header: given.header.take(),
        client_id: given.client_id.take(),
    })
}

impl Given {
    fn connection(&mut self) -> Result<String> {
        valid(self.words.pop().ok_or(USAGE)?)
    }
}

/// The contract's name pattern; a name is also part of a route.
fn valid(name: String) -> Result<String> {
    let rest = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_';
    let ok = name.len() <= 32 && name.starts_with(|first: char| first.is_ascii_lowercase()) && name.bytes().all(rest);
    if ok { Ok(name) } else { Err(USAGE) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(line: &str) -> Result<Invocation> {
        parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn a_line_names_one_operation_and_only_its_own_options() -> Result<()> {
        for (line, operation) in [
            ("list --json", "list"),
            ("add notion --no-browser", "add"),
            ("add github --auth key", "add"),
            ("key docs --timeout-seconds 5", "key"),
            ("app gmail --client-id SYNTHETIC_ID", "app"),
            ("signin gmail", "signin"),
            ("approval docs read-only", "approval"),
            ("remove docs", "remove"),
        ] {
            assert_eq!(given(line)?.command.operation(), operation, "{line}");
        }
        for line in [
            "",
            "restart",
            "list docs",
            "add",
            "add Docs",
            "add ../docs",
            "add https://127.0.0.1/mcp",
            "add http://127.0.0.1/mcp --name docs",
            "add https://user:SYNTHETIC_VALUE@127.0.0.1/mcp --name docs",
            "add notion --name docs",
            "add github --header X-Key --auth key",
            "add slack --auth own-app",
            "add github --auth key --client-id SYNTHETIC_ID",
            "key docs SYNTHETIC_VALUE",
            "key docs --key SYNTHETIC_VALUE",
            "key docs --key-file SYNTHETIC_VALUE",
            "app gmail",
            "app gmail --client-id a --client-id b",
            "app gmail --client-id a --client-secret SYNTHETIC_VALUE",
            "approval docs",
            "approval docs sometimes",
            "remove docs --no-browser",
            "signin docs --config x",
        ] {
            assert!(given(line).is_err(), "{line}");
        }
        Ok(())
    }

    #[test]
    fn a_server_by_address_carries_its_name_way_and_header() -> Result<()> {
        let line = "add https://127.0.0.1/mcp --name docs --auth key --header X-Key";
        let Command::Add(add) = given(line)?.command else {
            return Err(USAGE);
        };
        assert_eq!(
            serde_json::to_value(add.connect(ConnectionAuthV2::Key)).unwrap(),
            serde_json::json!({
                "operation":"connect", "version":2, "name":"docs", "auth":"key", "header":"X-Key",
                "url":"https://127.0.0.1/mcp"
            })
        );
        Ok(())
    }
}
