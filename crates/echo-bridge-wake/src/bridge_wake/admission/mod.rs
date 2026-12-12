//! Session admission: the voice owner's projection that the Port OS endpoint, the screen and the wakes
//! start, inject into, park and end sessions through, with its speaker link and the notices the voice
//! run reports. It sits below the endpoint and the voice (ADR 0056, layer 3).
use super::{LiveWakes, PendingWake, WakeInbox};
use echo_contracts::endpoint::{
    AssistantReport, AssistantState, EndSessionReply, EndedReason, Reply, Report, SessionEnded, SessionOrigin,
    SpeakerReport, StartSessionReply,
};
use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    sync::{Mutex, Notify, broadcast, mpsc, watch},
    time::{Duration, Instant},
};

const RECENT_ENDS: usize = 32;
#[cfg(test)]
mod loop_tests;
mod notice;
pub use notice::{Notice, Receipt, ServeNotice, SessionNotice, Stats};
mod park;
pub use park::ParkChanges;
pub mod reminder_owner;
pub mod remote_start;
pub mod speaker;
/// How long a screen action's start may take to open a call and append its text.
pub const SCREEN_START_WINDOW: Duration = Duration::from_secs(12);

tokio::task_local! {
    pub static CURRENT: Voice;
}

#[derive(Clone)]
pub struct Voice {
    state: watch::Sender<View>,
    ended: broadcast::Sender<Ended>,
    starts: mpsc::Sender<remote_start::Start>,
    inbox: std::sync::Arc<Mutex<mpsc::Receiver<remote_start::Start>>>,
    new_start: std::sync::Arc<Notify>,
    wakes: LiveWakes,
    pub speaker: speaker::Control,
}

impl Default for Voice {
    fn default() -> Self {
        let (state, _) = watch::channel(View::default());
        let (ended, _) = broadcast::channel(RECENT_ENDS);
        let (starts, inbox) = mpsc::channel(1);
        Self {
            state,
            ended,
            starts,
            inbox: std::sync::Arc::new(Mutex::new(inbox)),
            new_start: std::sync::Arc::new(Notify::new()),
            wakes: LiveWakes::default(),
            speaker: speaker::Control::default(),
        }
    }
}

#[derive(Clone)]
struct Session {
    id: String,
    origin: SessionOrigin,
    state: AssistantState,
    ending: RemoteEnd,
    user_ended: bool,
    admitted: bool,
    park: Option<super::park::Episode>,
    awaiting_wake_queue: bool,
}

/// The authorized end request belongs to this endpoint session, even after
/// its voice run and the endpoint's active projection have retired.
#[derive(Clone, Default)]
pub struct RemoteEnd(Arc<AtomicBool>);

impl RemoteEnd {
    #[must_use]
    pub fn requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    #[must_use]
    pub fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone)]
pub struct Ended {
    session: Session,
    reason: EndedReason,
    at: std::time::SystemTime,
    pub instant: Instant,
}

impl Ended {
    #[must_use]
    pub fn report(&self, ended_at: String) -> Report {
        Report {
            session_ended: Some(SessionEnded {
                session_id: self.session.id.clone(),
                origin: self.session.origin,
                reason: self.reason,
                ended_at,
            }),
            ..Report::default()
        }
    }

    /// # Errors
    /// The instant is outside the endpoint timestamp range.
    pub fn time(&self) -> Result<String, crate::Error> {
        echo_bridge_core::utc::endpoint_timestamp(self.at)
    }
}

#[derive(Default, Clone)]
pub struct View {
    ready: bool,
    disabled: bool,
    muted: bool,
    active: Option<Session>,
    recent: VecDeque<(String, EndedReason)>,
    pub speaker: echo_link::SpeakerState,
}

impl View {
    /// The state report, unstamped. Speaker state is sent once both values are known.
    #[must_use]
    pub fn report(&self) -> Report {
        let active = self.active.as_ref().filter(|session| session.admitted);
        let state = if self.muted {
            AssistantState::Muted
        } else {
            active.map_or(AssistantState::Idle, |session| session.state)
        };
        let speaker = self.speaker;
        Report {
            speaker: speaker
                .volume
                .zip(speaker.muted)
                .map(|(volume, muted)| SpeakerReport { volume, muted }),
            assistant: Some(AssistantReport::new(
                state,
                active.map(|session| (session.id.as_str(), session.origin)),
            )),
            ..Report::default()
        }
    }
}

impl Voice {
    pub fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).ok()
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<View> {
        self.state.subscribe()
    }

    pub async fn with_speaker<T>(&self, client: &impl echo_link::EchoLink, work: impl Future<Output = T>) -> T {
        self.speaker.scope(client, &self.state, work).await
    }

    #[must_use]
    pub fn terminal(&self) -> broadcast::Receiver<Ended> {
        self.ended.subscribe()
    }

    #[must_use]
    pub fn remote_end(&self) -> Option<RemoteEnd> {
        self.state
            .borrow()
            .active
            .as_ref()
            .map(|session| session.ending.clone())
    }

    pub async fn start(
        &self,
        payload: echo_contracts::endpoint::StartSession,
        received: Instant,
        lease: watch::Receiver<()>,
        trace: Option<&crate::bridge_trace::Trace>,
    ) -> Reply {
        Box::pin(WakeInbox::new(self.clone(), lease, trace).portos(payload, received)).await
    }

    #[must_use]
    pub fn live_wakes(&self) -> LiveWakes {
        self.wakes.clone()
    }

    /// # Errors
    /// No active, unparked session takes the wake; it is handed back.
    pub fn inject_for(&self, wake: PendingWake, run: Option<&Arc<()>>) -> Result<Reply, Box<PendingWake>> {
        self.inject_scoped(wake, run, None)
    }

    /// # Errors
    /// No active, unparked session of `owner`'s call takes the wake; it is handed back.
    pub fn inject_scoped(
        &self,
        mut wake: PendingWake,
        run: Option<&Arc<()>>,
        owner: Option<&RemoteEnd>,
    ) -> Result<Reply, Box<PendingWake>> {
        let view = self.state.borrow();
        let Some(active) = view.active.as_ref().filter(|session| {
            session.park.is_none()
                && owner.is_none_or(|owner| !session.awaiting_wake_queue && owner.same_session(&session.ending))
        }) else {
            return Err(Box::new(wake));
        };
        let reply = if view.muted {
            Reply::refused("MUTED")
        } else if view.disabled {
            Reply::refused("DISABLED")
        } else {
            if active.admitted && !active.ending.requested() && !active.user_ended && view.ready {
                match self.wakes.enqueue_for(wake, run) {
                    Ok(()) => {
                        return Ok(Reply::StartSession(StartSessionReply::delivered(
                            &active.id,
                            active.state,
                        )));
                    }
                    Err((_, refused)) => wake = *refused,
                }
            }
            Reply::busy(&active.id, active.origin)
        };
        drop(view);
        wake.record(
            "wake.dropped",
            serde_json::json!({"reason":reply.code().to_ascii_lowercase()}),
        );
        wake.resolve(super::Settlement::Failed);
        Ok(reply)
    }

    pub async fn submit(
        &self,
        payload: echo_contracts::endpoint::StartSession,
        received: Instant,
        lease: watch::Receiver<()>,
        options: (Option<Duration>, Option<remote_start::WakeStart>),
    ) -> Reply {
        self.submit_scoped(payload, received, lease, options, None).await
    }

    pub async fn submit_scoped(
        &self,
        payload: echo_contracts::endpoint::StartSession,
        received: Instant,
        lease: watch::Receiver<()>,
        options: (Option<Duration>, Option<remote_start::WakeStart>),
        owner: Option<RemoteEnd>,
    ) -> Reply {
        let owner = owner.or_else(|| self.park_scope());
        if let Some(refusal) = self.start_refusal_for(owner.as_ref()) {
            return refusal;
        }
        let (mut start, reply) = remote_start::Start::new(payload, received, lease, options);
        start.owner = owner;
        let deadline = start.reply_deadline();
        if Instant::now() >= deadline || self.starts.try_send(start).is_err() {
            return unavailable();
        }
        self.new_start.notify_one();
        tokio::time::timeout_at(deadline, reply)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(unavailable)
    }

    pub async fn next_start(&self) -> remote_start::Start {
        match self.inbox.lock().await.recv().await {
            Some(start) => start,
            None => std::future::pending().await,
        }
    }

    /// # Errors
    /// No request id could be made.
    pub fn begin_remote(&self, state: AssistantState) -> Result<String, crate::Error> {
        let id = echo_mcp_auth::new_request_id().map_err(|_| crate::Error::Unavailable)?;
        self.state.send_modify(|view| {
            view.active = Some(Session {
                id: id.clone(),
                origin: SessionOrigin::Remote,
                state,
                ending: RemoteEnd::default(),
                user_ended: false,
                admitted: false,
                park: None,
                awaiting_wake_queue: false,
            });
        });
        Ok(id)
    }

    pub fn remote_failed(&self) {
        self.finish(EndedReason::Error);
    }

    pub fn remote_admitted(&self, id: &str) {
        self.state.send_if_modified(|view| {
            if let Some(session) = view
                .active
                .as_mut()
                .filter(|session| session.id == id && !session.admitted)
            {
                session.admitted = true;
                return true;
            }
            false
        });
    }

    #[must_use]
    pub fn close_requested(&self) -> bool {
        self.state
            .borrow()
            .active
            .as_ref()
            .is_some_and(|session| session.ending.requested())
    }

    pub fn close_finished(&self) {
        self.finish(EndedReason::Completed);
    }

    pub async fn start_waiting(&self) {
        loop {
            let notified = self.new_start.notified();
            if self.starts.capacity() == 0 {
                return;
            }
            notified.await;
        }
    }

    pub fn seed_mute(&self, muted: bool) {
        self.state.send_modify(|view| view.muted = muted);
    }

    pub fn unavailable(&self) {
        self.state.send_modify(|view| view.ready = false);
        self.finish(EndedReason::Error);
    }

    /// # Errors
    /// No request id could be made for a session the device started.
    pub fn observe(&self, notice: &ServeNotice) -> Result<(), crate::Error> {
        match notice {
            ServeNotice::Ready => self.state.send_modify(|view| view.ready = true),
            ServeNotice::Listening | ServeNotice::Session(SessionNotice::Started) => {
                if self.state.borrow().active.is_none() {
                    let id = echo_mcp_auth::new_request_id().map_err(|_| crate::Error::Unavailable)?;
                    self.state.send_modify(|view| {
                        view.active = Some(Session {
                            id,
                            origin: SessionOrigin::Wake,
                            state: AssistantState::Listening,
                            ending: RemoteEnd::default(),
                            user_ended: false,
                            admitted: true,
                            park: None,
                            awaiting_wake_queue: false,
                        });
                    });
                }
            }
            ServeNotice::Kill(disabled) => self.state.send_modify(|view| view.disabled = *disabled),
            ServeNotice::Device(echo_link::LinkEvent::Mute(muted))
            | ServeNotice::Session(SessionNotice::Run(Notice::Device(echo_link::LinkEvent::Mute(muted)))) => {
                self.state.send_modify(|view| view.muted = *muted);
            }
            ServeNotice::Session(SessionNotice::Run(Notice::Thinking)) => self.phase(AssistantState::Thinking),
            ServeNotice::Session(SessionNotice::Run(Notice::ReplyStarted)) => self.phase(AssistantState::Speaking),
            ServeNotice::Session(SessionNotice::Run(Notice::ReplyPlayed)) => self.phase(AssistantState::Listening),
            ServeNotice::Unanswered { reason } => {
                self.finish(if *reason == "no_response" {
                    EndedReason::Timeout
                } else {
                    EndedReason::Error
                });
            }
            ServeNotice::Session(SessionNotice::Completed(_)) if !self.has_park() => {
                self.finish(EndedReason::Completed);
            }
            ServeNotice::Session(SessionNotice::Run(Notice::SessionTool(receipt)))
                if receipt.tool == "end_session" && receipt.outcome == "applied" =>
            {
                self.state.send_modify(|view| {
                    if let Some(active) = &mut view.active {
                        active.user_ended = true;
                    }
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn phase(&self, state: AssistantState) {
        self.state.send_if_modified(|view| {
            let Some(active) = &mut view.active else { return false };
            if active.state == state {
                return false;
            }
            active.state = state;
            true
        });
    }

    pub async fn ending(&self) {
        let mut states = self.subscribe();
        let _ = states
            .wait_for(|view| view.active.as_ref().is_some_and(|session| session.ending.requested()))
            .await;
    }
}

/// Ending a session that already ended succeeds, whatever ended it.
fn ended(view: &View, id: &str, found: bool) -> Option<Reply> {
    if view.recent.iter().any(|(session, _)| session == id) {
        return Some(Reply::EndSession(EndSessionReply::closed(view.muted)));
    }
    (!found).then(not_found)
}

#[must_use]
pub fn not_found() -> Reply {
    Reply::refused("NOT_FOUND")
}

pub async fn ending() {
    if let Some(voice) = Voice::current() {
        voice.ending().await;
    } else {
        std::future::pending::<()>().await;
    }
}

#[must_use]
pub fn close_requested() -> bool {
    Voice::current().is_some_and(|voice| voice.close_requested())
}

/// Run `work` with a voice owner of its own when no endpoint provides one, so
/// a screen action can still start a session (design 4.4, amended 2026-12-03).
pub fn local_scope<F: Future>(work: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(Voice::default(), work)
}

pub async fn start_waiting() {
    if let Some(voice) = Voice::current() {
        voice.start_waiting().await;
    } else {
        std::future::pending::<()>().await;
    }
}

#[must_use]
pub fn unavailable() -> Reply {
    Reply::refused("NOT_READY")
}
