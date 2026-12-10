//! One repeating feed per camera, with a single newest frame and independent readers.
use super::{FeedWatch, Frame, FrameFeed, FrameRequest, FrameSource, StreamEnd};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

const MIN_INTERVAL: Duration = Duration::from_millis(200);
const MAX_INTERVAL: Duration = Duration::from_secs(60);

pub(crate) type StreamFrame = Frame;
pub(crate) type CameraRefusal = StreamEnd;

#[derive(Clone)]
pub(crate) struct FrameBus {
    source: Arc<dyn FrameSource>,
    newest: Newest,
    request: FrameRequest,
}

/// The snapshot projection and all bus handles for the same camera share this state.
#[derive(Clone, Default)]
pub(crate) struct Newest(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    next_id: u64,
    active: Option<Active>,
}

struct Active {
    readers: BTreeMap<u64, FrameRequest>,
    updates: watch::Sender<Option<StreamEnd>>,
    running: Running,
    request: FrameRequest,
    /// A new native feed can restart its sequence without ending the subscriptions.
    revision: u64,
    published: u64,
    latest: Option<Published>,
}

struct Running {
    forwarder: Forwarder,
    feed: FrameFeed,
}

struct Forwarder(JoinHandle<()>);

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Published {
    frame: Arc<StreamFrame>,
    at: Instant,
}

pub(crate) struct FrameSub {
    bus: FrameBus,
    id: u64,
    updates: watch::Receiver<Option<StreamEnd>>,
    seen: u64,
    dropped: u64,
}

impl FrameBus {
    pub(crate) fn new(source: Arc<dyn FrameSource>, request: FrameRequest) -> Self {
        let newest = source.shared_stream().unwrap_or_default();
        Self {
            source,
            newest,
            request,
        }
    }

    pub(crate) fn subscribe(&self, every: Duration) -> Result<FrameSub, CameraRefusal> {
        if every > MAX_INTERVAL {
            return Err(StreamEnd::Camera);
        }
        let mut state = self.newest.0.lock().map_err(|_| StreamEnd::Camera)?;
        state.validate();
        let id = state.next_id;
        state.next_id += 1;
        let request = FrameRequest {
            interval: every.max(MIN_INTERVAL),
            ..self.request
        };
        if let Some(active) = state.active.as_mut() {
            let effective = combine(active.request, request);
            self.reconfigure(&mut state, effective)?;
        } else {
            let running = self.forward(self.source.start(request)?, id);
            state.active = Some(Active {
                readers: BTreeMap::new(),
                updates: watch::channel(None).0,
                running,
                request,
                revision: id,
                published: 0,
                latest: None,
            });
        }
        let active = state.active.as_mut().ok_or(StreamEnd::Unavailable)?;
        active.readers.insert(id, request);
        let seen = active.published.saturating_sub(u64::from(active.latest.is_some()));
        Ok(FrameSub {
            bus: self.clone(),
            id,
            updates: active.updates.subscribe(),
            seen,
            dropped: 0,
        })
    }

    pub(crate) fn newest(&self, max_age: Duration) -> Option<Arc<StreamFrame>> {
        self.newest.fresh(max_age).map(|(frame, _)| frame)
    }

    fn forward(&self, feed: FrameFeed, revision: u64) -> Running {
        let task = tokio::spawn(forward(Arc::downgrade(&self.newest.0), revision, feed.watch()));
        Running {
            forwarder: Forwarder(task),
            feed,
        }
    }

    fn reconfigure(&self, state: &mut State, request: FrameRequest) -> Result<(), StreamEnd> {
        let Some(active) = state.active.take() else {
            return Ok(());
        };
        if active.request == request {
            state.active = Some(active);
            return Ok(());
        }
        let Active {
            readers,
            updates,
            running,
            published,
            ..
        } = active;
        let Running { forwarder, feed } = running;
        drop(forwarder);
        let revision = state.next_id;
        state.next_id += 1;
        match feed.replace(request, || self.source.start(request)) {
            Ok(feed) => {
                state.active = Some(Active {
                    readers,
                    updates,
                    running: self.forward(feed, revision),
                    request,
                    revision,
                    published,
                    latest: None,
                });
                Ok(())
            }
            Err(end) => {
                updates.send_replace(Some(end));
                Err(end)
            }
        }
    }
}

fn combine(first: FrameRequest, second: FrameRequest) -> FrameRequest {
    FrameRequest {
        interval: first.interval.min(second.interval),
        max_bytes: first.max_bytes.min(second.max_bytes),
        max_duration: first.max_duration.min(second.max_duration),
    }
}

impl State {
    /// Test the upstream observations before returning any cached pixels, even
    /// if the forwarding task has yet to be scheduled.
    fn validate(&mut self) {
        if let Some(end) = self.active.as_ref().and_then(|active| active.running.feed.reason()) {
            self.end(end);
        }
    }

    fn end(&mut self, end: StreamEnd) {
        if let Some(active) = self.active.take() {
            drop(active.running);
            active.updates.send_replace(Some(end));
        }
    }
}

impl Newest {
    pub(in crate::bridge_endpoint::snapshot) fn fresh(
        &self,
        max_age: Duration,
    ) -> Option<(Arc<StreamFrame>, Duration)> {
        let mut state = self.0.lock().ok()?;
        state.validate();
        let latest = state.active.as_ref()?.latest.as_ref()?;
        let age = latest.at.elapsed();
        (age < max_age).then(|| (latest.frame.clone(), age))
    }
}

impl FrameSub {
    /// Take the newest unread frame, or `None` permanently after revocation.
    pub(crate) async fn recv(&mut self) -> Option<Arc<StreamFrame>> {
        loop {
            if let Some((frame, _)) = self.read(true).ok()? {
                return Some(frame);
            }
            self.updates.changed().await.ok()?;
        }
    }

    /// Wait for end even when vision's send pacing is holding a frame.
    pub(crate) async fn wait_end(&mut self) -> StreamEnd {
        while self.updates.changed().await.is_ok() {
            if let Some(reason) = *self.updates.borrow() {
                return reason;
            }
        }
        self.end_reason()
    }

    pub(crate) fn end_reason(&self) -> StreamEnd {
        (*self.updates.borrow()).unwrap_or(StreamEnd::Unavailable)
    }

    /// Read again at the send tick: a newer frame may have replaced the one
    /// that woke the view, or the subscription may have been revoked.
    pub(crate) fn latest(&mut self) -> Result<Option<(Arc<StreamFrame>, u64)>, StreamEnd> {
        self.read(false)
    }

    /// Recheck the frame after encoding it, before handing it to the event channel.
    pub(crate) fn still_latest(&self, frame: &Arc<StreamFrame>) -> Result<bool, StreamEnd> {
        let newest = self.bus.newest(Duration::MAX);
        if let Some(end) = *self.updates.borrow() {
            return Err(end);
        }
        Ok(newest.as_ref().is_some_and(|newest| Arc::ptr_eq(newest, frame)))
    }

    fn read(&mut self, only_unread: bool) -> Result<Option<(Arc<StreamFrame>, u64)>, StreamEnd> {
        let mut state = self.bus.newest.0.lock().map_err(|_| StreamEnd::Camera)?;
        state.validate();
        let active = state
            .active
            .as_ref()
            .filter(|active| active.readers.contains_key(&self.id))
            .ok_or_else(|| self.end_reason())?;
        let Some(latest) = &active.latest else { return Ok(None) };
        if only_unread && active.published == self.seen {
            return Ok(None);
        }
        self.dropped += active.published.saturating_sub(self.seen).saturating_sub(1);
        self.seen = active.published;
        Ok(Some((latest.frame.clone(), active.revision)))
    }
}

impl Drop for FrameSub {
    fn drop(&mut self) {
        let Ok(mut state) = self.bus.newest.0.lock() else {
            return;
        };
        state.validate();
        let Some(active) = state.active.as_mut() else { return };
        if active.readers.remove(&self.id).is_none() {
            return;
        }
        if let Some(request) = active.readers.values().copied().reduce(combine) {
            // On a failed replacement, reconfigure ends all remaining readers.
            let _ = self.bus.reconfigure(&mut state, request);
        } else {
            state.end(StreamEnd::Unavailable);
        }
    }
}

async fn forward(state: Weak<Mutex<State>>, revision: u64, mut feed: FeedWatch) {
    loop {
        let frame = feed.frames.borrow_and_update().clone();
        if !publish(&state, revision, frame) {
            return;
        }
        feed.changed().await;
    }
}

fn publish(state: &Weak<Mutex<State>>, revision: u64, frame: Option<Arc<StreamFrame>>) -> bool {
    let Some(state) = state.upgrade() else { return false };
    let Ok(mut state) = state.lock() else { return false };
    state.validate();
    let Some(active) = state.active.as_mut().filter(|active| active.revision == revision) else {
        return false;
    };
    if let Some(frame) = frame
        && active
            .latest
            .as_ref()
            .is_none_or(|latest| !Arc::ptr_eq(&latest.frame, &frame))
    {
        active.published += 1;
        active.latest = Some(Published {
            frame,
            at: Instant::now(),
        });
        active.updates.send_replace(None);
    }
    true
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod bus_tests;
