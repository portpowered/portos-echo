//! Which Port OS sign-in the endpoint is paired under. Port OS accepts one
//! device authorization per `DPoP` key and records a pairing's auth link on
//! the device authorization that exchanged, so the committed grant's public
//! key names the sign-in. Another committed sign-in pairs again; after an
//! unlink the endpoint stays off until a different sign-in commits or
//! Settings change the endpoint.
use super::{Status, note};
use crate::bridge_mcp::Grant;
use std::{
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::watch, time::sleep};

/// How often the endpoint looks for a different committed sign-in, or for a
/// linked grant while it follows the link.
const POLL: Duration = Duration::from_millis(250);

/// The sign-in a restart is measured from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Since {
    /// Nothing to compare yet: pairing has not chosen a grant.
    #[default]
    Unset,
    /// The sign-in pairing chose, or the one an unlink retired (`None` when
    /// the grant was already gone).
    SignIn(Option<String>),
}

/// The committed sign-in; `None` without a grant.
async fn committed(current_grant: &impl Fn() -> Option<Arc<Grant>>) -> Option<String> {
    current_grant()?.pairing().await
}

/// The sign-in the running pairing is bound to, shared with its watcher.
#[derive(Default)]
pub(super) struct Bound(Mutex<Since>);

impl Bound {
    pub(super) fn set(&self, since: Since) {
        if let Ok(mut bound) = self.0.lock() {
            *bound = since;
        }
    }

    fn get(&self) -> Since {
        self.0.lock().map_or_default(|bound| bound.clone())
    }

    /// The sign-in an unlink retires: the one pairing chose, or none when
    /// pairing had not chosen a grant.
    pub(super) fn retired(&self) -> Since {
        match self.get() {
            Since::Unset => Since::SignIn(None),
            since @ Since::SignIn(_) => since,
        }
    }

    /// Resolve once a different sign-in than the bound one is committed.
    pub(super) async fn changed(&self, current_grant: &impl Fn() -> Option<Arc<Grant>>) {
        loop {
            sleep(POLL).await;
            let Since::SignIn(bound) = self.get() else {
                continue;
            };
            if let Some(now) = committed(current_grant).await
                && bound.as_deref() != Some(now.as_str())
            {
                return;
            }
        }
    }
}

/// Keeps the endpoint off after an unlink until a different sign-in commits
/// or Settings change the endpoint.
#[derive(Default)]
pub(super) struct Parking {
    retired: Since,
    name: Option<String>,
}

impl Parking {
    /// The endpoint name to activate now: `None` while disabled or parked.
    /// `retired` is the sign-in an unlink just cleared; `signed_in` says a
    /// different sign-in committed since the last call.
    pub(super) fn admit(&mut self, name: Option<&str>, retired: Option<Since>, signed_in: bool) -> Option<String> {
        if let Some(retired) = retired {
            self.retired = retired;
        } else if signed_in || name != self.name.as_deref() {
            self.retired = Since::Unset;
        }
        self.name = name.map(str::to_owned);
        name.filter(|_| self.retired == Since::Unset).map(str::to_owned)
    }

    /// The sign-in a parked endpoint waits to see replaced.
    pub(super) fn since(&self) -> Since {
        self.retired.clone()
    }
}

/// Whether this Echo holds a linked Port OS grant: what an unset
/// `portos_endpoint.enabled` follows.
pub(crate) fn linked(grant: Option<&Grant>) -> bool {
    grant.is_some_and(|grant| grant.link_status() == echo_screen_contract::settings_v1::LinkStatusV1::Linked)
}

/// An endpoint that follows the link stays `off` until the grant is linked,
/// so a link made on the screen starts it without a restart.
pub(super) async fn await_link(current_grant: &impl Fn() -> Option<Arc<Grant>>, off: impl Fn()) {
    while !linked(current_grant().as_deref()) {
        off();
        sleep(POLL).await;
    }
}

/// Wait for a linked grant whose sign-in covers the endpoint: both audiences
/// and the endpoint scopes. An older grant shows Relink until it is relinked,
/// and the trace names why once per change of reason.
pub(super) async fn linked_owner(
    current_grant: &impl Fn() -> Option<Arc<Grant>>,
    api_base: &str,
    status: &watch::Sender<Status>,
    trace: Option<&crate::bridge_trace::Trace>,
) -> Arc<Grant> {
    let mut waiting = None;
    loop {
        let reason = match current_grant() {
            None => "no_grant",
            Some(owner) if owner.link_status() != echo_screen_contract::settings_v1::LinkStatusV1::Linked => "unlinked",
            Some(owner) => match owner.endpoint_unready(api_base).await {
                None => {
                    status.send_replace(Status::Connecting);
                    note(
                        trace,
                        "endpoint.linked",
                        serde_json::json!({ "waited": waiting.is_some() }),
                    );
                    return owner;
                }
                Some(reason) => reason,
            },
        };
        if waiting.replace(reason) != Some(reason) {
            note(
                trace,
                "endpoint.relink_waiting",
                serde_json::json!({ "reason": reason }),
            );
        }
        status.send_if_modified(|value| {
            let changed = !matches!(value, Status::Relink);
            *value = Status::Relink;
            changed
        });
        sleep(Duration::from_millis(250)).await;
    }
}

/// A usable grant can already exist before a fresh installation. Only the committed
/// exchange tells us whether this endpoint has just been paired for the first time.
pub(super) fn exchanged(trace: Option<&crate::bridge_trace::Trace>, attempts: u32, existing_link: bool) {
    note(trace, "endpoint.exchanged", serde_json::json!({ "attempts": attempts }));
    if !existing_link && PAIRED.try_with(|listener| listener.paired(trace)).is_err() {
        let skipped = serde_json::json!({ "reason": "speaker_unavailable" });
        note(trace, "connect.chime_skipped", skipped);
    }
}

/// Who chimes when the endpoint is paired for the first time: the voice runtime's connect
/// earcon, which sits above the endpoint, so the endpoint owns this port (ADR 0056).
pub trait PairedListener: Sync {
    /// The endpoint was just paired for the first time.
    fn paired(&self, trace: Option<&crate::bridge_trace::Trace>);
}

tokio::task_local! { static PAIRED: &'static dyn PairedListener; }

/// Run `work` with `listener` hearing the first pairings made inside it; outside a scope a
/// first pairing records that no speaker chimed. A plain function, not `async`: the scope
/// wraps `work` once instead of holding it twice.
pub fn paired_scope<F: Future>(listener: &'static dyn PairedListener, work: F) -> impl Future<Output = F::Output> {
    PAIRED.scope(listener, work)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlink_parks_until_another_sign_in_or_a_settings_change() {
        let a = || Some(Since::SignIn(Some("a".into())));
        let mut parking = Parking::default();
        assert_eq!(parking.admit(Some("Hall"), None, false).as_deref(), Some("Hall"));
        assert_eq!(parking.admit(Some("Hall"), a(), false), None);
        assert_eq!(parking.since(), Since::SignIn(Some("a".into())));
        assert_eq!(parking.admit(Some("Hall"), None, false), None);
        assert_eq!(parking.admit(Some("Hall"), None, true).as_deref(), Some("Hall"));
        assert_eq!(parking.since(), Since::Unset);
        assert_eq!(parking.admit(Some("Hall"), a(), false), None);
        assert_eq!(parking.admit(Some("Kitchen"), None, false).as_deref(), Some("Kitchen"));
        assert_eq!(parking.admit(None, a(), false), None);
        assert_eq!(parking.admit(None, None, true), None);
    }

    #[test]
    fn an_unlink_retires_the_chosen_sign_in() {
        let bound = Bound::default();
        assert_eq!(bound.retired(), Since::SignIn(None));
        bound.set(Since::SignIn(Some("a".into())));
        assert_eq!(bound.retired(), Since::SignIn(Some("a".into())));
    }
}
