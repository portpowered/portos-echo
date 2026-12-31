//! What a `connection` command prints: one JSON event a line, or plain text.
//! Text from the Echo is escaped, and no secret reaches this module.
use super::{Outcome, Stop, browser};
use crate::{Failure, Result, cli::output};
use echo_screen_contract::settings_v2::{
    CatalogConnectionV2, ConnectionApprovalV2, ConnectionAuthV2, ConnectionSigninV2, ConnectionStatusV2, ConnectionsV2,
    SavedConnectionV2,
};
use serde_json::{Value, json};
use std::io::{self, Write as _};

#[derive(Clone, Copy)]
pub(super) struct Screen {
    pub(super) operation: &'static str,
    pub(super) json: bool,
    pub(super) browser: bool,
}

impl Screen {
    pub(super) fn waiting(self) {
        self.say(&json!({"type":"instruction", "message":WAITING}), WAITING);
    }

    /// Show the redirect address the user's own app must list.
    pub(super) fn redirect(self, service: &CatalogConnectionV2) {
        if let Some(text) = registered(service) {
            let event = json!({
                "type":"instruction", "message":REDIRECT, "name":service.name, "redirect_url":service.redirect_url
            });
            self.say(&event, &text);
        }
    }

    /// Show the sign-in page's address and open it.
    pub(super) fn page(self, card: &ConnectionSigninV2, open: impl Fn(&str) -> bool) -> Result<()> {
        if !browser::is_page(&card.url) {
            return Err(Failure("connection_page_invalid"));
        }
        let event = json!({
            "type":"signin", "name":card.name, "url":card.url, "expires_at_unix":card.expires_at_unix
        });
        self.say(&event, &format!("{PAGE}\n{}", card.url));
        if self.browser && !open(&card.url) {
            let _ = writeln!(io::stderr(), "No browser could be opened. Open the address yourself.");
        }
        Ok(())
    }

    fn say(self, event: &Value, text: &str) {
        let mut out = io::stdout().lock();
        let _ = if self.json {
            writeln!(out, "{event}")
        } else {
            writeln!(out, "{text}")
        }
        .and_then(|()| out.flush());
    }

    /// Show how the command ended and return its exit code.
    pub(super) fn finish(self, result: Result<Outcome, Stop>) -> i32 {
        let mut event = json!({"type":"result", "command":"connection", "operation":self.operation});
        event["ok"] = json!(result.is_ok());
        let stop = match result {
            Ok(outcome) => {
                let text = outcome.show(&mut event);
                self.say(&event, &text);
                return 0;
            }
            Err(stop) => stop,
        };
        let (error, reason, why) = match stop {
            Stop::Refused(message) => ("connection_refused", "message", plain(&message)),
            Stop::Failed(Failure(error)) => {
                let error = match error {
                    "setup_timeout" | "adb_timeout" => "connection_timeout",
                    "setup_cancelled" => "connection_cancelled",
                    error => error,
                };
                (error, "fix", fix(error).to_owned())
            }
        };
        event["error"] = json!(error);
        event[reason] = json!(why);
        if self.json {
            self.say(&event, "");
        } else {
            let _ = writeln!(io::stderr(), "echo-setup: {error}. {why}");
        }
        if error == "connection_timeout" { 3 } else { 1 }
    }
}

const WAITING: &str = "Asking the Echo to start the sign-in. It starts once no conversation is open on the Echo.";
const REDIRECT: &str = "Your own app must list this redirect address, exactly as it is:";
const PAGE: &str = "Sign in on this page. This PC must be on the Echo's Wi-Fi. The browser may warn once about the \
    Echo's own certificate: choose Advanced, then continue. If the page is the Echo's own, choose Sign in and leave its box empty. Leave this command running until it ends.";

impl Outcome {
    /// Add this to the result event, and say it in plain text.
    fn show(&self, event: &mut Value) -> String {
        match self {
            Self::List(state) => {
                event["connections"] = json!(state.connections);
                event["catalog"] = json!(state.catalog);
                list(state)
            }
            Self::One(connection) => {
                event["connection"] = json!(connection);
                line(connection)
            }
            Self::Removed(name) => {
                event["name"] = json!(name);
                format!("{name}: removed")
            }
        }
    }
}

fn list(state: &ConnectionsV2) -> String {
    let own_app = |connection: &&SavedConnectionV2| connection.auth == ConnectionAuthV2::OwnApp;
    let mut lines = Vec::new();
    for connection in &state.connections {
        lines.push(line(connection));
        let service = Some(connection).filter(own_app).and_then(|connection| {
            let same = |service: &&CatalogConnectionV2| service.name == connection.name;
            state.catalog.iter().find(same)
        });
        lines.extend(service.and_then(registered));
    }
    if lines.is_empty() {
        lines.push("No connections yet.".into());
    }
    let new = |name: &str| !state.connections.iter().any(|connection| connection.name == name);
    for service in state.catalog.iter().filter(|service| new(&service.name)) {
        let ways: Vec<&str> = service.auth.iter().copied().map(way).collect();
        let (name, display) = (plain(&service.name), plain(&service.display_name));
        lines.push(format!("Can be added: {name} ({display}), {}", ways.join(" or ")));
        lines.extend(registered(service));
    }
    lines.join("\n")
}

fn registered(service: &CatalogConnectionV2) -> Option<String> {
    let url = service.redirect_url.as_deref()?;
    Some(format!("{REDIRECT}\n{}", plain(url)))
}

fn line(connection: &SavedConnectionV2) -> String {
    let status = match connection.status {
        ConnectionStatusV2::Checking => "checking",
        ConnectionStatusV2::Connected => "connected",
        ConnectionStatusV2::NeedsSignin => "needs sign-in",
        ConnectionStatusV2::NeedsKey if connection.auth == ConnectionAuthV2::OwnApp => "needs its app",
        ConnectionStatusV2::NeedsKey => "needs its key",
        ConnectionStatusV2::Pending => "ready once no conversation is open on the Echo",
        ConnectionStatusV2::Error => "not working",
    };
    let approval = match connection.approval {
        ConnectionApprovalV2::Approve => "may make changes",
        ConnectionApprovalV2::ReadOnly => "read only",
    };
    let (name, display) = (plain(&connection.name), plain(&connection.display_name));
    let unsigned = connection.auth == ConnectionAuthV2::OwnApp
        && connection.key_set
        && connection.status != ConnectionStatusV2::Connected;
    let next = if unsigned {
        format!(". Then sign in with: echo-setup connection signin {name}")
    } else {
        String::new()
    };
    format!(
        "{name} ({display}), {}: {status}, {approval}{next}",
        way(connection.auth)
    )
}

/// The way in as `--auth` names it.
fn way(auth: ConnectionAuthV2) -> &'static str {
    match auth {
        ConnectionAuthV2::Oauth => "oauth",
        ConnectionAuthV2::OwnApp => "own-app",
        ConnectionAuthV2::Key => "key",
    }
}

/// Text from the Echo, bounded and with nothing a terminal would act on.
fn plain(text: &str) -> String {
    let mut plain = String::new();
    for character in text.chars().take(600) {
        if character.is_control() {
            plain.extend(character.escape_default());
        } else {
            plain.push(character);
        }
    }
    plain
}

fn fix(error: &'static str) -> &'static str {
    match error {
        "connection_port_in_use" => {
            "Another program on this PC uses the port the sign-in returns to (8766 unless the Echo's config changed it). Close it. If an adb forward was left behind, remove it with: adb forward --remove tcp:8766"
        }
        "connection_timeout" => "It did not finish in time. Run it again, with a longer --timeout-seconds if needed.",
        "connection_cancelled" => "Cancelled.",
        "connection_unknown" => "The Echo has no connection of that name. See: echo-setup connection list",
        "connection_exists" => {
            "The Echo already has a connection of that name. Use connection signin, key or app for it, or remove it first."
        }
        "connection_not_in_catalog" => {
            "The Echo does not know that service. Add it by its https address with --name NAME, or see: echo-setup connection list"
        }
        "connection_auth_mismatch" => {
            "This connection signs in another way. To change that, remove it and add it again with --auth."
        }
        "connection_uses_key" => "This connection uses a key, not a sign-in. Use: echo-setup connection key NAME",
        "connection_app_missing" => "Store your own app first: echo-setup connection app NAME --client-id ID",
        "connection_client_id_required" => {
            "This service needs your own app. Pass its client id with --client-id; its secret is asked for."
        }
        "connection_input_invalid" => "Give one line without spaces, at most 4096 characters.",
        "connection_prompt_unavailable" => "This terminal cannot hide what you type. Pipe the secret on stdin instead.",
        "connection_signin_unfinished" => {
            "The sign-in ended without connecting. Try again with: echo-setup connection signin NAME"
        }
        "connection_unsupported" => "The installed bridge has no connections yet. Update it with: echo-setup update",
        "connection_unavailable" | "connection_bridge_unreachable" => {
            "The Echo's bridge did not answer. Run echo-setup doctor, then try again."
        }
        "connection_page_invalid" => "The Echo gave a sign-in address that is not a web page. Update the bridge.",
        "setup_forward_cleanup_failed" => {
            "An adb forward may be left on this PC. See adb forward --list, and remove it with adb forward --remove."
        }
        "adb_required"
        | "hassmic_required"
        | "exactly_one_device_required"
        | "device_selection_failed"
        | "device_not_ready" => output::fix(error),
        _ => "Check the USB connection and run echo-setup doctor, then try again.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_the_echo_cannot_drive_the_terminal() {
        assert_eq!(plain("a\u{1b}[2J\nb"), "a\\u{1b}[2J\\nb");
        assert_eq!(plain(&"x".repeat(700)).len(), 600);
    }

    #[test]
    fn a_page_is_checked_then_opened_unless_it_is_only_to_be_printed() {
        let screen = |browser| Screen {
            operation: "signin",
            json: false,
            browser,
        };
        let card = |url: &str| ConnectionSigninV2 {
            name: "docs".into(),
            input: echo_screen_contract::settings_v2::ConnectionInputV2::Signin,
            url: url.into(),
            expires_at_unix: 1,
        };
        let opened = std::cell::RefCell::new(Vec::new());
        let open = |url: &str| {
            opened.borrow_mut().push(url.to_owned());
            true
        };
        let page = "https://signin.example.invalid/a"; // lint-rules: allow-literal synthetic sign-in page, never contacted
        assert_eq!(screen(true).page(&card(page), open), Ok(()));
        assert_eq!(screen(false).page(&card(page), open), Ok(()));
        let refused = screen(true).page(&card("file:///etc/hosts"), open);
        assert_eq!(refused, Err(Failure("connection_page_invalid")));
        assert_eq!(*opened.borrow(), [page]);
    }
}
