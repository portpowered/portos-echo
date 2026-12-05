//! The route declaration: one `route-discovery-report` naming this Echo and
//! every interface it answers. Each gateway connection sends it before its
//! first state report (so after pairing's token refresh), but only when it
//! differs from the last declaration Port OS accepted under this auth link;
//! that one's hash is kept beside the pairing record (`RouteRecord`).
use crate::bridge_endpoint::{note, route::RouteRecord};
use echo_contracts::endpoint::{
    ECHO_MODEL,
    capability::RouteInterface,
    wire::{self, RouteIdentity},
};
use portos_device::{Delivery, Outbox, REPLY_WINDOW};
use serde_json::json;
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
    /// with its HTTP status), is sent again on the next connection.
    pub(in crate::bridge_endpoint) async fn declare(
        &self,
        device_id: &str,
        interfaces: &[RouteInterface],
        outbox: &Outbox<'_>,
        trace: Option<&crate::bridge_trace::Trace>,
    ) {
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
        let outcome = match encoded {
            None => "refused",
            Some(bytes) => {
                let hash = fingerprint(self.auth_link, &bytes);
                if self.record.declared().as_deref() == Some(hash.as_str()) {
                    "unchanged"
                } else {
                    match outbox.deliver(Some(bytes), Instant::now() + REPLY_WINDOW).await {
                        Delivery::Answered => match self.record.accept(hash) {
                            Ok(()) => "accepted",
                            Err(_) => "unsaved",
                        },
                        Delivery::Unrouted => "unrouted",
                        Delivery::Expired => "expired",
                        Delivery::Refused { status } => {
                            http_status = Some(status);
                            "refused"
                        }
                    }
                }
            }
        };
        let fields = json!({ "outcome": outcome, "interfaces": interfaces.len(), "http_status": http_status });
        note(trace, "endpoint.declared", fields);
    }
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
}
