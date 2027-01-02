//! The paired screen can check the one signed release channel and confirm an
//! offered version. Only the updater chooses a release source or install target.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    Status,
    Check,
    Install { version: String },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Status {
    pub phase: String,
    pub installed: Option<String>,
    pub available: Option<String>,
    /// Total size of the release, when known.
    pub bytes: Option<u64>,
    /// A fixed code, never a raw download URL or an installer diagnostic.
    pub error: Option<String>,
}

pub(super) fn decode(bytes: &[u8]) -> Option<Command> {
    // Empty struct variants reject additional fields even on status and check.
    #[derive(Deserialize)]
    #[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
    enum Body {
        Status {},
        Check {},
        Install { version: String },
    }
    match serde_json::from_slice(bytes).ok()? {
        Body::Status {} => Some(Command::Status),
        Body::Check {} => Some(Command::Check),
        Body::Install { version } => stable(&version).then_some(Command::Install { version }),
    }
}

pub(crate) fn stable(version: &str) -> bool {
    let mut parts = version.split('.');
    (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && (part == "0" || !part.starts_with('0'))
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u64>().is_ok()
        })
    }) && parts.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_updates_only_accept_exact_commands_and_canonical_release_versions() {
        assert_eq!(decode(br#"{"action":"status"}"#), Some(Command::Status));
        assert_eq!(decode(br#"{"action":"check"}"#), Some(Command::Check));
        assert_eq!(
            decode(br#"{"action":"install","version":"0.12.3"}"#),
            Some(Command::Install {
                version: "0.12.3".into()
            })
        );
        for value in [
            "",
            "1.2",
            "1.2.3.4",
            "1.2.3-dev",
            "01.2.3",
            "1.+2.3",
            "v1.2.3",
            "1.2.3 ",
            "1.2./file",
            "1.2.18446744073709551616",
            "https://example.invalid", // lint-rules: allow-literal rejected update metadata only
        ] {
            let body = serde_json::json!({"action":"install", "version":value});
            assert_eq!(decode(body.to_string().as_bytes()), None);
        }
    }
}
