//! The Echo on the shared Port OS device link (`portos-device`): one generic
//! Port OS Device route, this Echo's `deviceId`. Each connection declares the
//! route (when the declaration changed), then reports its attributes as the
//! voice or player changes; commands go to the session, speaker, snapshot and screen
//! owners. Every message is encoded by `echo_contracts::endpoint::wire`.
#[path = "transport/declaration.rs"]
mod declaration;
mod uplink;

use super::{
    Status, commands, note,
    screen::ScreenCommands,
    settings_service::remote,
    snapshot::Camera,
    voice::{Ended as SessionEnded, Voice},
};
pub(super) use declaration::Declared;
use echo_contracts::endpoint::{
    Report,
    media::{Playback, State as PlayerState},
    wire,
};
use echo_mcp_auth::EndpointTokenSource;
use futures_util::StreamExt;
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
pub const REPORT_REFRESH: Duration = Duration::from_secs(600);

// The player is push-only. Port OS marks its samples stale after 30 s.
// An advancing decoder already supplies samples. Never use this timer to
// represent a stalled playback clock as fresh progress.
fn refresh_interval(player: Option<&Playback>) -> Duration {
    match player.map(|value| value.state) {
        Some(PlayerState::Stopped | PlayerState::Paused | PlayerState::Error) => Duration::from_secs(20),
        _ => REPORT_REFRESH,
    }
}

pub(super) struct Transport {
    link: Gateway,
    pub(super) camera: Camera,
    /// The screen's A2UI, face and audio owners.
    pub(super) screen: ScreenCommands,
    /// Bound only for the lifetime of an opted-in Settings owner.
    pub(super) settings: Option<remote::Port>,
    pub(super) trace: Option<crate::bridge_trace::Trace>,
    /// Bumped on route discovery and after replacing a live declaration.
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
            settings: None,
            trace: None,
            routes: watch::channel(()).0,
        })
    }

    /// Hold the gateway connection for `auth_link`; commands address `device_id`.
    /// `declared` names the route and keeps the hash of the last declaration
    /// Port OS accepted.
    pub(super) async fn serve(
        &self,
        auth_link: &str,
        device_id: &str,
        declared: &Declared<'_>,
        tokens: &dyn EndpointTokenSource,
        state: &watch::Sender<Status>,
    ) -> Status {
        let served = Served {
            transport: self,
            device_id,
            declared,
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
    declared: &'a Declared<'a>,
}

impl Served<'_> {
    /// Declare the route's interfaces as they are now, unless Port OS has this one.
    async fn declare(&self, outbox: &Outbox<'_>) -> bool {
        let interfaces = commands::capabilities(&self.transport.screen, self.transport.settings.as_ref()).await;
        self.declared
            .declare(self.device_id, &interfaces, outbox, self.transport.trace.as_ref())
            .await
    }

    /// Declare again on each change of the faces the screen draws; never ends.
    async fn redeclare(&self, changes: Option<echo_screen_server::EmoteChanges>, outbox: &Outbox<'_>) {
        if let Some(mut changes) = changes {
            while changes.changed().await.is_ok() {
                // A replacement can invalidate every cached attribute, including
                // the idle assistant, speaker and player. Publish a new sample.
                if self.declare(outbox).await {
                    self.transport.route_found();
                }
            }
        }
        std::future::pending::<()>().await;
    }

    /// The report's one generic route message.
    fn report(&self, report: &Report) -> Option<Vec<u8>> {
        wire::message(self.device_id, report).encode()
    }

    /// Report the full state on connect, whenever it changes and once the
    /// route is found; each report is stamped when it is sent. A report Port
    /// OS could not route yet, or refused, is sent again with the next change,
    /// route or refresh.
    /// It runs only inside one live gateway connection: Port OS marks the
    /// device by its socket, so no state report goes out while disconnected.
    async fn report_state(&self, outbox: &Outbox<'_>) {
        let voice = Voice::current().unwrap_or_default();
        let mut states = voice.subscribe();
        let mut playback = self.transport.screen.playback();
        let mut routes = self.transport.routes.subscribe();
        let mut sent: Option<Report> = None;
        let mut reported = Instant::now();
        loop {
            let mut report = states.borrow_and_update().report();
            report.playback = playback.as_mut().map(|player| player.borrow_and_update().clone());
            let interval = refresh_interval(report.playback.as_ref());
            if sent.as_ref() != Some(&report) {
                let mut stamped = report.clone();
                stamped.sampled_at_ms = wall_ms();
                let delivery = outbox
                    .deliver(self.report(&stamped), Instant::now() + REPLY_WINDOW)
                    .await;
                let delivered = matches!(delivery, Delivery::Answered | Delivery::Expired);
                sent = delivered.then_some(report);
                reported = Instant::now();
            }
            // Reports address the deviceId, so a quiet connection still
            // refreshes its full state even if the route read-back never succeeds.
            tokio::select! {
                changed = states.changed() => if changed.is_err() { return },
                () = playback_changed(&mut playback) => {}
                Ok(()) = routes.changed() => sent = None,
                () = tokio::time::sleep_until(reported + interval) => sent = None,
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

/// A headless bridge reports only the existing voice and speaker attributes.
async fn playback_changed(playback: &mut Option<watch::Receiver<Playback>>) {
    if let Some(player) = playback {
        if player.changed().await.is_err() {
            *playback = None;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

impl Device for Served<'_> {
    /// Declare the route first (only when the declaration changed), then report
    /// state. The faces the active pack draws are declared again whenever they
    /// change, since Port OS refuses a face the route does not list.
    fn connected<'a>(&'a self, outbox: &'a Outbox<'a>) -> Job<'a> {
        Box::pin(async move {
            let changes = self.transport.screen.art_changes().await;
            self.declare(outbox).await;
            tokio::select! {
                () = self.report_state(outbox) => {}
                () = self.redeclare(changes, outbox) => {}
            }
        })
    }

    /// A session that ended on its own sends one `session-ended` event; a face
    /// a command showed reports `NEUTRAL` in an attribute report when it ends.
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
        let ended = ended.map(move |ended: SessionEnded| -> Job<'a> {
            Box::pin(async move {
                let body = ended.time().ok().and_then(|at| self.report(&ended.report(at)));
                outbox.send(body, ended.instant + REPLY_WINDOW).await;
            })
        });
        let faces = self.transport.screen.timeouts().map(move |mut report| -> Job<'a> {
            Box::pin(async move {
                report.sampled_at_ms = wall_ms();
                outbox.send(self.report(&report), Instant::now() + REPLY_WINDOW).await;
            })
        });
        Box::pin(futures_util::stream::select(ended, faces))
    }
}

impl CommandHandler for Served<'_> {
    fn handle<'a>(&'a self, command: Command, outbox: &'a Outbox<'a>) -> Job<'a> {
        Box::pin(async move {
            let deadline = command.deadline;
            let trace = self.transport.trace.as_ref();
            if let Some(port) = &self.transport.settings
                && let Some(name) = remote::name(&command.header)
            {
                let (report, restart) = port.reply(command, name, trace).await;
                outbox.send(self.report(&report), deadline).await;
                drop(restart);
                return;
            }
            let body = commands::reply(
                command,
                &self.transport.camera,
                &self.transport.screen,
                trace,
                |report| self.report(&report),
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
