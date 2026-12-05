//! The Echo Show on the shared Port OS device link (`portos-device`): one
//! route, this Echo's `deviceId`, whose state reports follow the voice and
//! whose commands go to the session, speaker and snapshot owners.
mod uplink;

use super::{
    Status, commands, note,
    screen::ScreenCommands,
    snapshot::Camera,
    voice::{Ended as SessionEnded, Voice},
};
use echo_contracts::endpoint::{Report, Uplink};
use echo_mcp_auth::EndpointTokenSource;
use futures_util::StreamExt;
#[cfg(test)]
pub(super) use portos_device::KEEPALIVE;
pub(super) use portos_device::REQUEST_TIMEOUT;
use portos_device::{
    Command, CommandHandler, Delivery, Device, Ended, Failure, Gateway, Job, Jobs, LinkEvents, LinkState, Outbox,
    REPLY_WINDOW, Routes,
};
use serde_json::json;
use std::time::{Duration, UNIX_EPOCH};
use tokio::{
    sync::{broadcast::error::RecvError, watch},
    time::Instant,
};

/// A connected bridge resends its full state at least this often.
pub(super) const REPORT_REFRESH: Duration = Duration::from_secs(600);

pub(super) struct Transport {
    link: Gateway,
    pub(super) camera: Camera,
    /// The screen's generative-ui and expression owners.
    pub(super) screen: ScreenCommands,
    pub(super) trace: Option<crate::bridge_trace::Trace>,
    /// Bumped when route discovery finds this device's route.
    routes: watch::Sender<()>,
}

impl Transport {
    /// `ca_pem` adds the bridge's configured roots (`codex.ca_file`) to both
    /// the gateway and the `/messages` client; the Echo has no native roots.
    pub(super) fn new(gateway: &str, api: &str, loopback: bool, ca_pem: Option<&[u8]>) -> Option<Self> {
        Some(Self {
            link: Gateway::new(gateway, api, loopback, ca_pem)?,
            camera: Camera::default(),
            screen: ScreenCommands::default(),
            trace: None,
            routes: watch::channel(()).0,
        })
    }

    /// Hold the gateway connection for `auth_link`; commands address `device_id`.
    pub(super) async fn serve(
        &self,
        auth_link: &str,
        device_id: &str,
        tokens: &dyn EndpointTokenSource,
        state: &watch::Sender<Status>,
    ) -> Status {
        let served = Served {
            transport: self,
            device_id,
        };
        let routes = Routes::new().with(device_id, &served);
        let events = Events {
            state,
            trace: self.trace.as_ref(),
        };
        // Boxed: the link's futures are deep, and the bridge's own sit above them.
        let link = Box::pin(self.link.serve(auth_link, tokens, &routes, &served, &events));
        match link.await {
            Ended::Unavailable => Status::Unavailable,
            Ended::Relink => Status::Relink,
        }
    }

    /// Port OS now routes this device: every live connection reports its full state again.
    pub(super) fn route_found(&self) {
        self.routes.send_replace(());
    }

    #[cfg(test)]
    pub(super) async fn check(&self, auth_link: &str, tokens: &dyn EndpointTokenSource) -> Result<(), Failure> {
        self.link.check(auth_link, tokens).await
    }
}

/// This Echo's one route on the link.
struct Served<'a> {
    transport: &'a Transport,
    device_id: &'a str,
}

impl Served<'_> {
    fn report(&self, report: Report) -> Option<Vec<u8>> {
        serde_json::to_vec(&Uplink::report(self.device_id, report)).ok()
    }

    /// Report the full state on connect, whenever it changes and once the
    /// route is found; each report is stamped when it is sent. A report Port
    /// OS could not route yet is sent again with the next change or route.
    /// It runs only inside one live gateway connection: Port OS marks the
    /// device by its socket, so no state report goes out while disconnected.
    /// After each routed full report the screen's registration follows in a
    /// report of its own, so a refused registration never costs the state.
    async fn report_state(&self, outbox: &Outbox<'_>) {
        let voice = Voice::current().unwrap_or_default();
        let mut states = voice.subscribe();
        let mut routes = self.transport.routes.subscribe();
        let mut sent: Option<Report> = None;
        let mut reported = Instant::now();
        loop {
            let report = states.borrow_and_update().report();
            if sent.as_ref() != Some(&report) {
                let full = sent.is_none();
                let mut stamped = report.clone();
                stamped.sampled_at_ms = wall_ms();
                let delivery = outbox
                    .deliver(self.report(stamped), Instant::now() + REPLY_WINDOW)
                    .await;
                sent = (delivery != Delivery::Unrouted).then_some(report);
                if full && sent.is_some() {
                    self.register(outbox).await;
                }
                reported = Instant::now();
            }
            // Reports address the deviceId, so a quiet connection still
            // refreshes its full state even if the route read-back never succeeds.
            tokio::select! {
                changed = states.changed() => if changed.is_err() { return },
                Ok(()) = routes.changed() => sent = None,
                () = tokio::time::sleep_until(reported + REPORT_REFRESH) => sent = None,
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

impl Served<'_> {
    /// Declare the screen's interfaces; a headless bridge declares none.
    async fn register(&self, outbox: &Outbox<'_>) {
        if let Some(mut registration) = self.transport.screen.registration() {
            registration.sampled_at_ms = wall_ms();
            outbox
                .deliver(self.report(registration), Instant::now() + REPLY_WINDOW)
                .await;
        }
    }
}

impl Device for Served<'_> {
    fn connected<'a>(&'a self, outbox: &'a Outbox<'a>) -> Job<'a> {
        Box::pin(self.report_state(outbox))
    }

    /// A session that ended on its own reports its end once.
    fn jobs<'a>(&'a self, outbox: &'a Outbox<'a>) -> Jobs<'a> {
        let terminal = Voice::current().unwrap_or_default().terminal();
        let ended = futures_util::stream::unfold(terminal, |mut terminal| async move {
            loop {
                match terminal.recv().await {
                    Ok(ended) => return Some((ended, terminal)),
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                }
            }
        });
        Box::pin(ended.map(move |ended: SessionEnded| -> Job<'a> {
            Box::pin(async move {
                let body = ended.time().ok().and_then(|at| self.report(ended.report(at)));
                outbox.send(body, ended.instant + REPLY_WINDOW).await;
            })
        }))
    }
}

impl CommandHandler for Served<'_> {
    fn handle<'a>(&'a self, command: Command, outbox: &'a Outbox<'a>) -> Job<'a> {
        Box::pin(async move {
            let deadline = command.deadline;
            let trace = self.transport.trace.as_ref();
            let body = commands::reply(
                command,
                &self.transport.camera,
                &self.transport.screen,
                trace,
                |report| self.report(report),
            )
            .await;
            self.transport.send_reply(outbox, body, deadline).await;
        })
    }
}

/// The link's lifecycle as Settings status and trace events.
struct Events<'a> {
    state: &'a watch::Sender<Status>,
    trace: Option<&'a crate::bridge_trace::Trace>,
}

impl LinkEvents for Events<'_> {
    fn state(&self, state: LinkState) {
        self.state.send_replace(match state {
            LinkState::Connecting => Status::Connecting,
            LinkState::Connected => Status::Connected,
        });
    }

    fn connecting(&self, fresh_token: bool) {
        note(
            self.trace,
            "endpoint.gateway_connecting",
            json!({ "fresh_token": fresh_token }),
        );
    }

    fn connected(&self) {
        note(self.trace, "endpoint.gateway_connected", json!({}));
    }

    fn closed(&self, code: Option<u16>, reason: &'static str, reconnect: bool) {
        let next = if reconnect { "reconnect" } else { "stop" };
        note(
            self.trace,
            "endpoint.gateway_closed",
            json!({ "close_code": code, "next": next, "reason": reason }),
        );
    }

    fn failed(&self, failure: Failure) {
        let fields = json!({
            "reason": failure.reason, "http_class": failure.http_status.map(super::http_class),
            "http_status": failure.http_status, "attempt": failure.attempt, "retry": failure.retry,
        });
        note(self.trace, "endpoint.gateway_failed", fields);
    }
}

/// Corrected wall-clock milliseconds since the Unix epoch.
pub(super) fn wall_ms() -> Option<i64> {
    let elapsed = crate::bridge_time::now().duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(elapsed.as_millis()).ok()
}

#[cfg(test)]
#[path = "transport/tls_tests.rs"]
mod tls_tests;
