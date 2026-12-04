//! Bounded synthetic OAuth grants: clients, single-use codes and bearer tokens.
//! Every value handed out or received as `state` is retained as a `Secret` so
//! T3 journeys can prove none of it reaches a trace or a log.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use echo_contracts::secret::Secret;
use sha2::{Digest as _, Sha256};
use std::collections::VecDeque;
use std::fmt::Write as _;

const LIMIT: usize = 256;

pub(crate) struct Client {
    pub id: String,
    pub redirects: Vec<String>,
}

pub(crate) struct Code {
    pub value: String,
    pub client: String,
    pub redirect: String,
    pub challenge: String,
}

pub(crate) struct Refresh {
    pub token: String,
    pub client: String,
}

#[derive(Default)]
pub(crate) struct Grants {
    salt: String,
    counter: u64,
    clients: VecDeque<Client>,
    codes: VecDeque<Code>,
    access: VecDeque<String>,
    refresh: VecDeque<Refresh>,
    issued: VecDeque<Secret<String>>,
}

fn push<T>(queue: &mut VecDeque<T>, value: T) {
    if queue.len() >= LIMIT {
        queue.pop_front();
    }
    queue.push_back(value);
}

impl Grants {
    /// `salt` keeps values from different spoofs distinct (the issuer origin).
    pub fn new(salt: String) -> Self {
        Self {
            salt,
            ..Self::default()
        }
    }

    pub fn mint(&mut self, kind: &str) -> String {
        self.counter += 1;
        let digest = Sha256::digest(format!("{kind}:{}:{}", self.counter, self.salt).as_bytes());
        format!("spoof-{kind}-{}", URL_SAFE_NO_PAD.encode(digest))
    }

    pub fn remember(&mut self, value: &str) {
        push(&mut self.issued, Secret::new(value.to_owned()));
    }

    pub fn issued(&self) -> Vec<Secret<String>> {
        self.issued
            .iter()
            .map(|value| Secret::new(value.expose().clone()))
            .collect()
    }

    pub fn register(&mut self, redirects: Vec<String>) -> String {
        let id = self.mint("client");
        push(
            &mut self.clients,
            Client {
                id: id.clone(),
                redirects,
            },
        );
        id
    }

    pub fn redirect_allowed(&self, client: &str, redirect: &str) -> bool {
        self.clients
            .iter()
            .any(|known| known.id == client && known.redirects.iter().any(|value| value == redirect))
    }

    pub fn grant_code(&mut self, client: &str, redirect: &str, challenge: &str) -> String {
        let code = self.mint("code");
        self.remember(&code);
        let grant = Code {
            value: code.clone(),
            client: client.into(),
            redirect: redirect.into(),
            challenge: challenge.into(),
        };
        push(&mut self.codes, grant);
        code
    }

    /// Single use: a presented code is consumed whether or not it verifies.
    pub fn take_code(&mut self, code: &str) -> Option<Code> {
        let index = self.codes.iter().position(|grant| grant.value == code)?;
        self.codes.remove(index)
    }

    pub fn issue_access(&mut self) -> String {
        let token = self.mint("access");
        self.remember(&token);
        push(&mut self.access, token.clone());
        token
    }

    pub fn issue_refresh(&mut self, client: &str) -> String {
        let token = self.mint("refresh");
        self.remember(&token);
        let grant = Refresh {
            token: token.clone(),
            client: client.into(),
        };
        push(&mut self.refresh, grant);
        token
    }

    pub fn refresh_valid(&self, token: &str, client: &str) -> bool {
        self.refresh
            .iter()
            .any(|grant| grant.token == token && grant.client == client)
    }

    pub fn accepts(&self, bearer: &str) -> bool {
        self.access.iter().any(|token| token == bearer)
    }

    /// `Fault::ExpireTokens`: every outstanding access and refresh token dies.
    pub fn expire(&mut self) {
        self.access.clear();
        self.refresh.clear();
    }
}

/// RFC 7636 S256: BASE64URL(SHA256(verifier)) without padding.
pub(crate) fn s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// HTTPS anywhere, or plain HTTP only to a loopback host.
pub(crate) fn redirect_permitted(redirect: &str) -> bool {
    if redirect.starts_with("https://") {
        return true;
    }
    let Some(rest) = redirect.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = if authority.starts_with('[') {
        authority.split_inclusive(']').next().unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or_default()
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// Percent-encodes everything outside the RFC 3986 unreserved set.
pub(crate) fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_rule_and_encoding() {
        assert!(redirect_permitted("http://[::1]:9/cb"));
        assert!(!redirect_permitted("http://127.0.0.1@echo.test/cb")); // lint-rules: allow-literal redirect string only parsed, never contacted
        assert!(!redirect_permitted("http://localhost.echo.test/cb")); // lint-rules: allow-literal redirect string only parsed, never contacted
        assert!(!redirect_permitted("ftp://127.0.0.1/cb"));
        assert_eq!(encode("http://127.0.0.1:9"), "http%3A%2F%2F127.0.0.1%3A9");
    }

    #[test]
    fn grants_are_bounded_and_expire() {
        let mut grants = Grants::default();
        let first = grants.issue_access();
        for _ in 0..LIMIT {
            grants.issue_access();
        }
        assert!(!grants.accepts(&first));
        let refresh = grants.issue_refresh("c");
        assert!(grants.refresh_valid(&refresh, "c"));
        grants.expire();
        assert!(!grants.refresh_valid(&refresh, "c"));
        assert_eq!(grants.issued().len(), LIMIT);
    }
}
