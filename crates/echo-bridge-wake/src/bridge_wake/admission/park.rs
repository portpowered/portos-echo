//! Admission fences between the parked session and its call generations.
use super::{AssistantState, Ended, EndedReason, RECENT_ENDS, RemoteEnd, Reply, Session, Voice, ended, unavailable};
use crate::{
    Error,
    bridge_wake::park::{By, Episode, Phase},
};
use std::sync::atomic::Ordering;
use tokio::{
    sync::watch,
    time::{Duration, Instant, sleep_until},
};

pub struct ParkChanges(watch::Receiver<super::View>);

impl ParkChanges {
    pub async fn changed(&mut self) {
        let _ = self.0.changed().await;
    }
}

pub(super) fn can_start(session: &Session, owner: Option<&RemoteEnd>) -> bool {
    !session.ending.requested()
        && !session.user_ended
        && owner.is_none_or(|owner| owner.same_session(&session.ending))
        && session.park.as_ref().is_some_and(|park| match park.phase {
            Phase::Closing => true,
            Phase::Waiting => park.until().is_some_and(|deadline| Instant::now() < deadline),
            Phase::Opening(_) => false,
        })
}

impl Voice {
    pub async fn wait_for_scoped_wake(&self, owner: &RemoteEnd) {
        let mut states = self.subscribe();
        let _ = states
            .wait_for(|view| {
                view.muted
                    || view.disabled
                    || !view.ready
                    || view.active.as_ref().is_none_or(|session| {
                        !owner.same_session(&session.ending)
                            || session.ending.requested()
                            || session.user_ended
                            || (!session.awaiting_wake_queue && session.park.as_ref().is_none_or(Episode::waiting))
                    })
            })
            .await;
    }

    #[must_use]
    pub fn park_changes(&self) -> ParkChanges {
        ParkChanges(self.subscribe())
    }

    #[must_use]
    pub fn waiting_park(&self) -> Option<(RemoteEnd, String, Instant)> {
        let view = self.state.borrow();
        let session = view.active.as_ref().filter(|session| can_start(session, None))?;
        let park = session.park.as_ref().filter(|park| park.waiting())?;
        Some((session.ending.clone(), park.run.clone(), park.until()?))
    }

    #[must_use]
    pub fn cancel_park(&self, run: &str) -> bool {
        let mut cancelled = false;
        self.finish_when(EndedReason::Remote, "explicit_end", |session| {
            if can_start(session, None)
                && session
                    .park
                    .as_ref()
                    .is_some_and(|park| park.waiting() && park.run == run)
            {
                cancelled = !session.ending.0.swap(true, Ordering::AcqRel);
            }
            cancelled
        });
        cancelled
    }

    pub fn park_waiting(&self) -> bool {
        self.state
            .borrow()
            .active
            .as_ref()
            .and_then(|session| session.park.as_ref())
            .is_some_and(Episode::waiting)
    }

    pub fn start_refusal_for(&self, owner: Option<&RemoteEnd>) -> Option<Reply> {
        let view = self.state.borrow();
        if view.muted {
            return Some(Reply::refused("MUTED"));
        }
        if view.disabled {
            return Some(Reply::refused("DISABLED"));
        }
        if let Some(active) = view.active.as_ref().filter(|active| !can_start(active, owner)) {
            return Some(Reply::busy(&active.id, active.origin));
        }
        if owner.is_some() && view.active.is_none() {
            return Some(unavailable());
        }
        (!view.ready).then(unavailable)
    }

    pub(super) fn finish(&self, reason: EndedReason) {
        self.finish_when(reason, "ended", |_| true);
    }

    pub(super) fn finish_when(&self, reason: EndedReason, trace_reason: &str, matches: impl FnOnce(&Session) -> bool) {
        let mut ended = None;
        self.state.send_if_modified(|view| {
            if !view.active.as_ref().is_some_and(matches) {
                return false;
            }
            let Some(session) = view.active.take() else {
                return false;
            };
            if let Some(park) = &session.park {
                park.end(&session.id, trace_reason);
            }
            if !session.admitted {
                return true;
            }
            let reason = match reason {
                EndedReason::Completed if session.ending.requested() => EndedReason::Remote,
                EndedReason::Completed if session.user_ended => EndedReason::User,
                _ if view.muted && session.park.is_none() => EndedReason::Muted,
                _ => reason,
            };
            if view.recent.len() == RECENT_ENDS {
                view.recent.pop_front();
            }
            view.recent.push_back((session.id.clone(), reason));
            ended = Some(Ended {
                session,
                reason,
                at: crate::bridge_time::now(),
                instant: Instant::now(),
            });
            true
        });
        if let Some(ended) = ended {
            let _ = self.ended.send(ended);
        }
    }

    /// End the session at once, in every state, and answer within 1 s.
    pub async fn end(&self, id: &str, received: Instant) -> Reply {
        let mut states = self.subscribe();
        let mut found = false;
        self.state.send_if_modified(|view| {
            let Some(active) = view.active.as_mut().filter(|session| session.id == id) else {
                return false;
            };
            found = true;
            !active.ending.0.swap(true, Ordering::AcqRel)
        });
        self.finish_when(EndedReason::Remote, "explicit_end", |session| {
            session.id == id && session.ending.requested() && session.park.as_ref().is_some_and(Episode::waiting)
        });
        if let Some(result) = ended(&states.borrow(), id, found) {
            return result;
        }
        let result = states.wait_for(|view| view.active.as_ref().is_none_or(|session| session.id != id));
        match tokio::time::timeout_at(received + Duration::from_secs(1), result).await {
            Ok(Ok(view)) => ended(&view, id, true).unwrap_or_else(unavailable),
            _ => unavailable(),
        }
    }

    #[must_use]
    pub fn has_park(&self) -> bool {
        self.state
            .borrow()
            .active
            .as_ref()
            .is_some_and(|session| session.park.is_some())
    }

    #[must_use]
    pub fn park_scope(&self) -> Option<RemoteEnd> {
        let view = self.state.borrow();
        let session = view.active.as_ref()?;
        session.park.as_ref()?;
        Some(session.ending.clone())
    }

    #[must_use]
    pub fn park_opening(&self) -> bool {
        self.state
            .borrow()
            .active
            .as_ref()
            .and_then(|session| session.park.as_ref())
            .is_some_and(|park| matches!(park.phase, Phase::Opening(_)))
    }

    pub fn request_park(&self, request: impl FnOnce(&RemoteEnd) -> Option<Episode>) {
        self.state.send_if_modified(|view| {
            let Some(session) = view.active.as_mut().filter(|session| {
                session.admitted && !session.ending.requested() && !session.user_ended && session.park.is_none()
            }) else {
                return false;
            };
            session.park = request(&session.ending);
            session.park.is_some()
        });
    }

    pub fn commit_park(&self, watches: usize) {
        self.state.send_if_modified(|view| {
            let Some(session) = &mut view.active else { return false };
            let Some(park) = session.park.as_mut().filter(|park| park.phase == Phase::Closing) else {
                return false;
            };
            park.commit(&session.id, watches);
            park.phase = Phase::Waiting;
            session.state = AssistantState::Idle;
            true
        });
        self.finish_when(EndedReason::Remote, "explicit_end", |session| {
            session.ending.requested() && session.park.as_ref().is_some_and(Episode::waiting)
        });
    }

    #[must_use]
    pub fn claim_park(&self, owner: Option<&RemoteEnd>, by: By) -> Option<String> {
        let mut claimed = None;
        self.state.send_if_modified(|view| {
            if view.muted || view.disabled || !view.ready {
                return false;
            }
            let Some(session) = view.active.as_mut().filter(|session| can_start(session, owner)) else {
                return false;
            };
            let Some(park) = session.park.as_mut().filter(|park| park.waiting()) else {
                return false;
            };
            park.phase = Phase::Opening(by);
            claimed = Some(session.id.clone());
            true
        });
        claimed
    }

    /// # Errors
    /// No parked session is opening, or it is ending, muted or disabled.
    pub fn resumed(&self, state: AssistantState) -> Result<(), Error> {
        let mut result = Ok(());
        self.state.send_if_modified(|view| {
            let Some(session) = &mut view.active else { return false };
            let Some(park) = &session.park else { return false };
            let Phase::Opening(by) = park.phase else { return false };
            if session.ending.requested() || view.muted || view.disabled {
                result = Err(Error::Control);
                return false;
            }
            park.resumed(&session.id, by);
            session.park = None;
            session.awaiting_wake_queue = true;
            session.state = state;
            true
        });
        result
    }

    pub fn wake_queue_bound(&self) {
        self.state.send_if_modified(|view| {
            view.active
                .as_mut()
                .is_some_and(|session| std::mem::take(&mut session.awaiting_wake_queue))
        });
    }

    pub fn reopen_failed(&self) {
        self.state.send_if_modified(|view| {
            let Some(park) = view.active.as_mut().and_then(|session| session.park.as_mut()) else {
                return false;
            };
            if !matches!(park.phase, Phase::Opening(_)) {
                return false;
            }
            park.phase = Phase::Waiting;
            park.trace.world().timer_due.notify_one();
            true
        });
    }

    pub fn finish_empty_park(&self, owner: &RemoteEnd) {
        self.finish_when(EndedReason::Completed, "watches_settled", |session| {
            owner.same_session(&session.ending) && session.park.as_ref().is_some_and(Episode::waiting)
        });
    }

    pub async fn park_expired(&self) -> RemoteEnd {
        let mut states = self.subscribe();
        loop {
            let waiting = states.borrow_and_update().active.as_ref().and_then(|session| {
                let park = session.park.as_ref().filter(|park| park.waiting())?;
                Some((session.ending.clone(), park.until()?))
            });
            match waiting {
                Some((owner, until)) => tokio::select! {
                    biased;
                    _ = states.changed() => (),
                    () = sleep_until(until) => return owner,
                },
                None => {
                    let _ = states.changed().await;
                }
            }
        }
    }

    pub fn finish_park_cap(&self, owner: &RemoteEnd) {
        self.finish_when(EndedReason::Timeout, "park_cap", |session| {
            owner.same_session(&session.ending) && session.park.as_ref().is_some_and(Episode::waiting)
        });
    }

    /// # Errors
    /// Admission refuses a start, or no park or session could be claimed.
    pub fn begin_start(&self, state: AssistantState, owner: Option<&RemoteEnd>) -> Result<String, super::Reply> {
        if let Some(refusal) = self.start_refusal_for(owner) {
            return Err(refusal);
        }
        if owner.is_some() || self.has_park() {
            return self.claim_park(owner, By::Wake).ok_or_else(unavailable);
        }
        self.begin_remote(state).map_err(|_| unavailable())
    }
}
