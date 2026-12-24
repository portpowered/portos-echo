//! The one sign-in that waits, and what its authorization URL says.
use super::{
    super::callback_front::CallbackFront,
    board::Posted,
    inputs::Way,
    one_time::{OneTime, Submission},
};
use echo_config::{ConnectionAuth, SettingsConnection};
use echo_contracts::secret::Secret;
use echo_screen_contract::{
    UiState,
    settings_v2::{ConnectionInputV2, ConnectionSigninV2},
};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    time::Instant,
};

const LISTENER_DEADLINE: Duration = Duration::from_secs(2);

/// One sign-in waiting for the phone.
pub(crate) struct Attempt {
    pub(crate) id: String,
    /// The saved name, or a `ChatGPT` connector's app id.
    pub(crate) name: String,
    pub(crate) display: String,
    pub(crate) deadline: Instant,
    pub(crate) waiting: Waiting,
    /// Shows the sign-in on the Settings page for as long as it waits.
    pub(crate) posted: Option<Posted>,
}

/// What a sign-in waits for.
pub(crate) enum Waiting {
    /// Codex's login: what the phone opens, the front it comes back to and
    /// Codex's own redirect, for cancelling through its listener.
    Device {
        phone: Phone,
        redirect: Redirect,
        front: CallbackFront,
        /// A loopback-only service's page, where the phone pastes the address
        /// it ended on.
        paste: Option<OneTime>,
    },
    /// The one-time page for a key or for an app's id and secret, and the
    /// entry they are for: it is saved with them.
    Page {
        phone: Phone,
        entry: SettingsConnection,
        front: CallbackFront,
        page: OneTime,
    },
    /// The user linking a `ChatGPT` connector, checked at `next_poll`.
    ChatGpt { next_poll: Instant },
}

/// What a waiting sign-in reports.
pub(crate) enum Event {
    Submitted(Submission),
    /// The Settings page gave it up.
    Cancelled,
}

/// What the QR code holds.
pub(crate) struct Phone {
    pub(crate) url: Secret<String>,
    pub(crate) expires_at_unix: u64,
}

impl Attempt {
    /// When the owner next has work: a `ChatGPT` check or the deadline.
    pub(crate) fn due(&self) -> Instant {
        match self.waiting {
            Waiting::ChatGpt { next_poll } => next_poll.min(self.deadline),
            Waiting::Device { .. } | Waiting::Page { .. } => self.deadline,
        }
    }

    /// The entry a one-time page waits to complete, when it is this one.
    pub(crate) fn entry(&self, name: &str, auth: ConnectionAuth) -> Option<SettingsConnection> {
        match &self.waiting {
            Waiting::Page { entry, .. } if entry.name == name && entry.auth == Some(auth) => Some(entry.clone()),
            _ => None,
        }
    }

    /// Whether this sign-in already is the way in that a new connect asks for.
    pub(crate) fn serves(&self, way: Way) -> bool {
        match (&self.waiting, way) {
            (Waiting::Device { .. }, Way::Signin) => true,
            (Waiting::Page { page, .. }, Way::Page(ask)) => page.asks(ask),
            _ => false,
        }
    }

    /// Whole minutes left, at least one.
    pub(crate) fn minutes(&self) -> u64 {
        let left = self.deadline.saturating_duration_since(Instant::now());
        left.as_secs().div_ceil(60).max(1)
    }

    fn phone(&self) -> Option<&Phone> {
        match &self.waiting {
            Waiting::Device { phone, .. } | Waiting::Page { phone, .. } => Some(phone),
            Waiting::ChatGpt { .. } => None,
        }
    }

    pub(crate) fn device_qr(&self) -> Option<UiState> {
        let phone = self.phone()?;
        Some(UiState::Connect {
            attempt_id: self.id.clone(),
            service: self.display.clone(),
            authorization_url: phone.url.expose().clone(),
            expires_at_unix: phone.expires_at_unix,
            muted: false,
        })
    }

    /// The same sign-in as the Settings page shows it.
    pub(crate) fn card(&self) -> Option<ConnectionSigninV2> {
        let phone = self.phone()?;
        Some(ConnectionSigninV2 {
            name: self.name.clone(),
            input: match &self.waiting {
                Waiting::Page { entry, .. } if entry.auth == Some(ConnectionAuth::Key) => ConnectionInputV2::Key,
                Waiting::Page { .. } => ConnectionInputV2::App,
                _ => ConnectionInputV2::Signin,
            },
            url: phone.url.expose().clone(),
            expires_at_unix: phone.expires_at_unix,
        })
    }

    /// What happens next to this sign-in, besides Codex's completion and the
    /// deadline. Cancellation safe.
    pub(crate) async fn event(&mut self) -> Event {
        let page = match &mut self.waiting {
            Waiting::Device { paste, .. } => paste.as_mut(),
            Waiting::Page { page, .. } => Some(page),
            Waiting::ChatGpt { .. } => None,
        };
        let submission = async {
            match page {
                Some(page) => page.next().await,
                None => std::future::pending().await,
            }
        };
        let cancelled = async {
            match &self.posted {
                Some(posted) => posted.cancelled().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            () = cancelled => Event::Cancelled,
            submission = submission => Event::Submitted(submission),
        }
    }
}

/// Where Codex's own listener expects the sign-in back.
pub(crate) struct Redirect {
    /// Still percent-encoded as Codex expects it back.
    pub(crate) state: String,
    path: String,
}

impl Redirect {
    /// Read the authorization URL's `state` and the path of its `redirect_uri`.
    pub(crate) fn of(authorization_url: &str) -> Option<Self> {
        let state = query_state(authorization_url)?;
        let path = redirect_path(authorization_url).unwrap_or_else(|| "/callback".into());
        Some(Self { state, path })
    }

    /// The target Codex's listener gets for the address the phone ended on,
    /// when that address is this sign-in's loopback redirect.
    pub(crate) fn target(&self, address: &str, port: u16) -> Option<String> {
        let url = reqwest::Url::parse(address.trim()).ok()?;
        let query = url.query()?;
        let expected = url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port() == Some(port)
            && url.path() == self.path
            && url.username().is_empty()
            && url.password().is_none()
            && query_state(url.as_str()).as_deref() == Some(self.state.as_str());
        expected.then(|| format!("{}?{query}", self.path))
    }

    /// Give Codex's listener the denial a browser would bring back, so its login ends now.
    pub(crate) async fn cancel(&self, port: u16) {
        let request = format!(
            "GET {}?error=access_denied&state={} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n",
            self.path, self.state
        );
        let _ = tokio::time::timeout(LISTENER_DEADLINE, async {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
            stream.write_all(request.as_bytes()).await?;
            let mut answer = [0; 256];
            stream.read(&mut answer).await.map(drop)
        })
        .await;
    }
}

/// `/callback` or `/callback/<id>` from the `redirect_uri` Codex sent.
fn redirect_path(authorization_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(authorization_url).ok()?;
    let (_, redirect) = url.query_pairs().find(|(name, _)| name == "redirect_uri")?;
    let path = reqwest::Url::parse(&redirect).ok()?.path().to_owned();
    let rest = path.strip_prefix("/callback")?;
    let one_segment = |segment: &str| !segment.is_empty() && !segment.contains('/');
    (rest.is_empty() || rest.strip_prefix('/').is_some_and(one_segment)).then_some(path)
}

/// The URL's `state`, still percent-encoded.
fn query_state(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    let query = query.split('#').next().unwrap_or_default();
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix("state="))
        .filter(|state| {
            !state.is_empty()
                && state.len() <= 512
                && state
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~%".contains(&byte))
        })
        .map(String::from)
}

/// `RandomState` seeds from the operating system, so ids differ across processes.
pub(crate) fn token() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(0);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    // lint-rules: allow-literal synthetic authorization URL, never contacted
    const URL: &str =
        "https://auth.example.invalid/a?state=s%2Bt&redirect_uri=http%3A%2F%2F127.0.0.1%3A8766%2Fcallback%2Fid1";

    #[test]
    fn only_this_sign_ins_own_loopback_redirect_reaches_codex() {
        let redirect = Redirect::of(URL).unwrap();
        let good = "http://127.0.0.1:8766/callback/id1?state=s%2Bt&code=c%2F1"; // lint-rules: allow-literal synthetic loopback redirect
        assert_eq!(
            redirect.target(&format!(" {good}\n"), 8766).unwrap(),
            "/callback/id1?state=s%2Bt&code=c%2F1"
        );
        for (from, to) in [
            ("127.0.0.1", "example.invalid"),
            ("127.0.0.1", "user@127.0.0.1"),
            ("http:", "https:"),
            ("8766", "8767"),
            ("id1", "id2"),
            ("s%2Bt", "other"),
            ("?state=s%2Bt&code=c%2F1", ""),
        ] {
            assert!(redirect.target(&good.replace(from, to), 8766).is_none(), "{from} {to}");
        }
    }
}
