//! The route declaration: one `route-discovery-report` naming this Echo and
//! every interface it answers. Each gateway connection sends it before its
//! first state report (so after pairing's token refresh), but only when it
//! differs from the last declaration Port OS accepted under this auth link;
//! that one's hash is kept beside the pairing record (`RouteRecord`).
use crate::bridge_endpoint::{note, route::RouteRecord};
use echo_contracts::endpoint::{
    CAPABILITY_PREFIX, ECHO_MODEL,
    capability::RouteInterface,
    wire::{self, RouteIdentity},
};
use portos_device::{Delivery, Outbox, REPLY_WINDOW};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tokio::time::Instant;

/// What the route declaration names, and where its accepted hash is kept.
pub(in crate::bridge_endpoint) struct Declared<'a> {
    pub(in crate::bridge_endpoint) auth_link: &'a str,
    pub(in crate::bridge_endpoint) device_name: &'a str,
    pub(in crate::bridge_endpoint) record: &'a RouteRecord,
}

impl Declared<'_> {
    /// Send the declaration unless Port OS already accepted this one. Only an
    /// answered post records it; anything else, a refusal included (traced
    /// with its HTTP status and [`refusal`]), is sent again on the next connection.
    /// Return whether the gateway accepted a new declaration, even if saving
    /// its local fingerprint failed.
    pub(in crate::bridge_endpoint) async fn declare(
        &self,
        device_id: &str,
        interfaces: &[RouteInterface],
        outbox: &Outbox<'_>,
        trace: Option<&crate::bridge_trace::Trace>,
    ) -> bool {
        let identity = RouteIdentity {
            device_id,
            device_name: self.device_name,
            model: ECHO_MODEL,
        };
        let message = wire::declaration(identity, interfaces);
        let encoded = message
            .encode()
            .filter(|_| wire::declaration_within_bounds(&message, interfaces));
        let mut http_status = None;
        let mut why = None;
        let mut accepted = false;
        let outcome = match encoded {
            None => "refused",
            Some(bytes) => {
                let hash = fingerprint(self.auth_link, &bytes);
                if self.record.declared().as_deref() == Some(hash.as_str()) {
                    "unchanged"
                } else {
                    let (delivery, body) = outbox
                        .deliver_explained(Some(bytes), Instant::now() + REPLY_WINDOW)
                        .await;
                    accepted = matches!(delivery, Delivery::Answered);
                    match delivery {
                        Delivery::Answered => match self.record.accept(hash) {
                            Ok(()) => "accepted",
                            Err(_) => "unsaved",
                        },
                        Delivery::Unrouted => "unrouted",
                        Delivery::Expired => "expired",
                        Delivery::Refused { status } => {
                            http_status = Some(status);
                            why = body.as_deref().and_then(refusal);
                            "refused"
                        }
                    }
                }
            }
        };
        let mut fields = json!({ "outcome": outcome, "interfaces": interfaces.len(), "http_status": http_status });
        if let Some(why) = why {
            fields["refusal"] = why;
        }
        note(trace, "endpoint.declared", fields);
        accepted
    }
}

/// The most refused items, and characters of one message, a trace row keeps.
const REFUSAL_ITEMS: usize = 4;
const REFUSAL_MESSAGE: usize = 160;

/// Why Port OS refused the declaration, from its error body: the error
/// `code` and, per refused item, its `code`, short `interface` name and
/// violation `message` (or the top-level `message` when there are no items).
/// Codes and interface names are kept only in their closed shapes; messages
/// lose every quoted span and id-like word and are cut to a bound, so the
/// row carries no ids and no user content.
fn refusal(body: &str) -> Option<Value> {
    let body: Value = serde_json::from_str(body).ok()?;
    let error = body.get("error").filter(|error| error.is_object()).unwrap_or(&body);
    let mut why = Map::new();
    if let Some(code) = error.get("code").and_then(code) {
        why.insert("code".into(), code.into());
    }
    let items: Vec<Value> = error
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(REFUSAL_ITEMS)
        .map(refused_item)
        .collect();
    if items.is_empty() {
        if let Some(message) = error.get("message").and_then(Value::as_str) {
            why.insert("message".into(), scrub(message).into());
        }
    } else {
        why.insert("errors".into(), items.into());
    }
    (!why.is_empty()).then_some(Value::Object(why))
}

/// One refused item: its code, short interface name and scrubbed message.
fn refused_item(item: &Value) -> Value {
    let mut kept = Map::new();
    if let Some(code) = item.get("code").and_then(code) {
        kept.insert("code".into(), code.into());
    }
    let interface = item.get("interface").and_then(Value::as_str);
    if let Some(interface) = interface
        .and_then(|name| name.strip_prefix(CAPABILITY_PREFIX))
        .filter(|name| {
            let kebab = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
            name.len() <= 64 && name.bytes().all(kebab)
        })
    {
        kept.insert("interface".into(), interface.into());
    }
    if let Some(message) = item.get("message").and_then(Value::as_str) {
        kept.insert("message".into(), scrub(message).into());
    }
    Value::Object(kept)
}

/// A Port OS error code: `UPPER_SNAKE`, at most 64 characters.
fn code(value: &Value) -> Option<&str> {
    value.as_str().filter(|code| {
        !code.is_empty() && code.len() <= 64 && code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
    })
}

/// `message` without its quoted spans or any word holding a digit (ids,
/// paths and versions), whitespace collapsed, cut at [`REFUSAL_MESSAGE`] characters.
fn scrub(message: &str) -> String {
    let unquoted: String = message.split('"').step_by(2).collect::<Vec<_>>().join("…");
    let words: Vec<&str> = unquoted
        .split_whitespace()
        .map(|word| {
            if word.bytes().any(|b| b.is_ascii_digit()) {
                "…"
            } else {
                word
            }
        })
        .collect();
    words.join(" ").chars().take(REFUSAL_MESSAGE).collect()
}

/// The hash of one declaration under one auth link: a new pairing declares again.
pub(in crate::bridge_endpoint) fn fingerprint(auth_link: &str, declaration: &[u8]) -> String {
    let mut digest = Sha256::new();
    digest.update(auth_link.as_bytes());
    digest.update([0]);
    digest.update(declaration);
    hex::encode(digest.finalize())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_auth_link_or_a_changed_declaration_declares_again() {
        let first = super::fingerprint("link-a", b"{\"routes\":[]}");
        assert_eq!(first, super::fingerprint("link-a", b"{\"routes\":[]}"));
        assert_eq!(first.len(), 64);
        assert_ne!(first, super::fingerprint("link-b", b"{\"routes\":[]}"));
        assert_ne!(first, super::fingerprint("link-a", b"{\"routes\":[{}]}"));
    }

    #[test]
    fn a_refusal_keeps_its_codes_interfaces_and_violations_without_ids() {
        // The body Port OS answers a declaration naming an interface outside the plugin's profile.
        let prefix = echo_contracts::endpoint::CAPABILITY_PREFIX;
        let body = serde_json::json!({"family":"BAD_REQUEST","code":"BAD_REQUEST",
            "message":"discovery rejected: 1 item(s) on plugin route(s) \"5e1ec7ed-0000-4000-8000-00000000ec40\" failed",
            "errors":[{"code":"UNDECLARED_CAPABILITY","family":"BAD_REQUEST","status":400,"version":"1.0",
                "interface":format!("{prefix}reminders-provider"),
                "pluginRouteId":"5e1ec7ed-0000-4000-8000-00000000ec40",
                "message":"the manifest of plugin port1/systems/zero/plugins/ba3ab3a3-c7ea does not declare this \
                    interface and version"}]});
        assert_eq!(
            super::refusal(&body.to_string()),
            Some(
                serde_json::json!({"code":"BAD_REQUEST","errors":[{"code":"UNDECLARED_CAPABILITY",
                "interface":"reminders-provider",
                "message":"the manifest of plugin … does not declare this interface and version"}]})
            )
        );
        let long = serde_json::json!({"error":{"code":"no such code","message":format!("\"hall-echo\" {}", "x ".repeat(200))}});
        let why = super::refusal(&long.to_string()).unwrap();
        assert!(why.get("code").is_none(), "only an UPPER_SNAKE code is kept");
        let message = why["message"].as_str().unwrap();
        assert!(message.starts_with("… x x") && message.chars().count() == super::REFUSAL_MESSAGE);
        assert_eq!(super::refusal("<html>bad gateway</html>"), None);
    }
}
