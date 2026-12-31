//! One repeating feed per camera, with a single newest frame and independent readers.
use super::{FeedWatch, Frame, FrameFeed, FrameRequest, FrameSource, FrameUpdate, StreamEnd};
use crate::bridge_camera::video::{JPEG_INTERVAL, RawVideo, VideoEnd, VideoRequest, VideoSub};
use std::{
    collections::BTreeMap,
    future::{Future, poll_fn},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};

const MIN_INTERVAL: Duration = Duration::from_millis(200);
const MAX_INTERVAL: Duration = Duration::from_secs(60);

pub type StreamFrame = Frame;
pub type CameraRefusal = StreamEnd;

#[derive(Clone)]
pub struct FrameBus {
    source: Arc<dyn FrameSource>,
    newest: Newest,
    request: FrameRequest,
}

/// The snapshot projection and all bus handles for the same camera share this state.
#[derive(Clone, Default)]
pub struct Newest(Arc<Mutex<State>>);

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
    /// The reader that has the stream's video.
    video: Option<u64>,
    /// A new native feed can restart its sequence without ending the subscriptions.
    revision: u64,
    /// Accepted frames from previous feeds in this subscription generation.
    previous_frames: u64,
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
    ordinal: u64,
}

pub struct FrameSub {
    bus: FrameBus,
    id: u64,
    updates: watch::Receiver<Option<StreamEnd>>,
    seen: u64,
    dropped: u64,
}

impl FrameBus {
    pub fn new(source: Arc<dyn FrameSource>, request: FrameRequest) -> Self {
        let newest = source.shared_stream().unwrap_or_default();
        Self {
            source,
            newest,
            request,
        }
    }

    /// # Errors
    /// The interval is above the longest allowed, or the bus is poisoned.
    pub fn subscribe(&self, every: Duration) -> Result<FrameSub, CameraRefusal> {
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
            let mut effective = combine(active.request, request);
            if active.video.is_some() {
                // A restart would cut the video: this reader takes its JPEG rate.
                effective.interval = JPEG_INTERVAL;
                if effective != active.request {
                    return Err(StreamEnd::Unavailable);
                }
            } else {
                self.reconfigure(&mut state, effective, None)?;
            }
        } else {
            self.open(&mut state, self.source.start(request)?, request, id);
        }
        let active = state.active.as_mut().ok_or(StreamEnd::Unavailable)?;
        active.readers.insert(id, request);
        // A joining reader can take the newest frame without owing drops on older uploads.
        let seen = active.previous_frames + active.running.feed.frame_count().saturating_sub(1);
        Ok(FrameSub {
            bus: self.clone(),
            id,
            updates: active.updates.subscribe(),
            seen,
            dropped: 0,
        })
    }

    /// The camera as H.264, for one reader at a time. JPEG readers stay
    /// subscribed and get one frame a second while the video runs.
    ///
    /// # Errors
    /// Why there is no video. `Unsupported` leaves running JPEG readers alone.
    pub fn subscribe_video(&self, video: VideoRequest) -> Result<VideoSub, VideoEnd> {
        let stopped = VideoEnd::Stopped;
        let mut state = self.newest.0.lock().map_err(|_| stopped(StreamEnd::Camera))?;
        state.validate();
        if state.active.as_ref().is_some_and(|active| active.video.is_some()) {
            return Err(stopped(StreamEnd::Unavailable));
        }
        self.source.video_ready()?;
        let id = state.next_id;
        state.next_id += 1;
        let request = FrameRequest {
            interval: JPEG_INTERVAL,
            ..self.request
        };
        let raw = if let Some(active) = &state.active {
            let effective = FrameRequest {
                interval: JPEG_INTERVAL,
                ..combine(active.request, request)
            };
            self.reconfigure(&mut state, effective, Some((id, video)))
                .map_err(stopped)?
        } else {
            let (feed, raw) = self.source.start_video(request, video).map_err(stopped)?;
            self.open(&mut state, feed, request, id);
            Some(raw)
        };
        let active = state.active.as_mut().ok_or(stopped(StreamEnd::Unavailable))?;
        active.video = Some(id);
        active.readers.insert(id, request);
        let raw = raw.ok_or(stopped(StreamEnd::Camera))?;
        Ok(VideoSub::new(self.clone(), id, active.updates.subscribe(), raw))
    }

    /// Why the reader's stream is over, from the shutter, the mute and the app
    /// themselves; none while it runs.
    pub(in crate::bridge_camera) fn ended(
        &self,
        id: u64,
        updates: &watch::Receiver<Option<StreamEnd>>,
    ) -> Option<StreamEnd> {
        let Ok(mut state) = self.newest.0.lock() else {
            return Some(StreamEnd::Camera);
        };
        state.validate();
        if state.reader(id).is_some() {
            return None;
        }
        Some((*updates.borrow()).unwrap_or(StreamEnd::Unavailable))
    }

    /// Remove a reader: the stream goes on as the others need it, or stops.
    pub(in crate::bridge_camera) fn leave(&self, id: u64) {
        let Ok(mut state) = self.newest.0.lock() else {
            return;
        };
        state.validate();
        let Some(active) = state.active.as_mut() else { return };
        if active.readers.remove(&id).is_none() {
            return;
        }
        let Some(request) = active.readers.values().copied().reduce(combine) else {
            state.end(StreamEnd::Unavailable);
            return;
        };
        if active.video.is_none_or(|video| video == id) {
            // On a failed replacement, reconfigure ends all remaining readers.
            let _ = self.reconfigure(&mut state, request, None);
        }
    }

    /// # Panics
    /// The bus lock is poisoned.
    #[cfg(test)]
    #[must_use]
    pub fn reader_count(&self) -> usize {
        self.newest
            .0
            .lock()
            .unwrap()
            .active
            .as_ref()
            .map_or(0, |active| active.readers.len())
    }

    #[cfg(test)]
    #[must_use]
    pub fn frame_updates(&self) -> Option<watch::Receiver<Option<StreamEnd>>> {
        Some(self.newest.0.lock().ok()?.active.as_ref()?.updates.subscribe())
    }

    #[must_use]
    pub fn newest(&self, max_age: Duration) -> Option<Arc<StreamFrame>> {
        self.newest.newest(max_age)
    }

    fn open(&self, state: &mut State, feed: FrameFeed, request: FrameRequest, revision: u64) {
        state.active = Some(Active {
            readers: BTreeMap::new(),
            updates: watch::channel(None).0,
            running: self.forward(feed, revision),
            request,
            video: None,
            revision,
            previous_frames: 0,
            latest: None,
        });
    }

    fn forward(&self, feed: FrameFeed, revision: u64) -> Running {
        let task = tokio::spawn(forward(Arc::downgrade(&self.newest.0), revision, feed.watch()));
        Running {
            forwarder: Forwarder(task),
            feed,
        }
    }

    /// Restart the app's stream for another request, or to start or stop its video.
    fn reconfigure(
        &self,
        state: &mut State,
        request: FrameRequest,
        video: Option<(u64, VideoRequest)>,
    ) -> Result<Option<RawVideo>, StreamEnd> {
        let Some(active) = state.active.take() else {
            return Ok(None);
        };
        if active.request == request && active.video.is_none() && video.is_none() {
            state.active = Some(active);
            return Ok(None);
        }
        let Active {
            readers,
            updates,
            running,
            previous_frames,
            ..
        } = active;
        let Running { forwarder, feed } = running;
        drop(forwarder);
        let previous = feed.watch();
        let revision = state.next_id;
        state.next_id += 1;
        let restart = || match video {
            None => self.source.start(request).map(|feed| (feed, None)),
            Some((_, video)) => {
                let (feed, raw) = self.source.start_video(request, video)?;
                Ok((feed, Some(raw)))
            }
        };
        match feed.replace(request, video.map(|(_, video)| video), restart) {
            Ok((feed, raw)) => {
                state.active = Some(Active {
                    readers,
                    updates,
                    running: self.forward(feed, revision),
                    request,
                    video: video.map(|(id, _)| id),
                    revision,
                    // The old guard is gone, so this includes uploads the forwarder never saw.
                    previous_frames: previous_frames + previous.frames.borrow().0,
                    latest: None,
                });
                Ok(raw)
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
        look: false,
        look_hz: None,
        frames: true,
    }
}

impl State {
    fn reader(&self, id: u64) -> Option<&Active> {
        self.active.as_ref().filter(|active| active.readers.contains_key(&id))
    }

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
    pub(in crate::bridge_camera) fn newest(&self, max_age: Duration) -> Option<Arc<StreamFrame>> {
        self.fresh(max_age).map(|(frame, _)| frame)
    }

    pub(in crate::bridge_camera) fn fresh(&self, max_age: Duration) -> Option<(Arc<StreamFrame>, Duration)> {
        let mut state = self.0.lock().ok()?;
        state.validate();
        let latest = state.active.as_ref()?.latest.as_ref()?;
        let age = latest.at.elapsed();
        (age < max_age).then(|| (latest.frame.clone(), age))
    }
}

impl FrameSub {
    /// Take the newest unread frame, or `None` permanently after revocation.
    pub async fn recv(&mut self) -> Option<Arc<StreamFrame>> {
        loop {
            if let Some((frame, _)) = self.read(true).ok()? {
                return Some(frame);
            }
            self.updates.changed().await.ok()?;
        }
    }

    /// Take the newest unread frame at the reader's own sampling tick.
    ///
    /// # Errors
    /// The subscription was revoked or its stream ended.
    pub fn try_recv(&mut self) -> Result<Option<(Arc<StreamFrame>, u64)>, StreamEnd> {
        self.read(true)
    }

    /// Wait for end even when vision's send pacing is holding a frame.
    pub async fn wait_end(&self) -> StreamEnd {
        let mut updates = self.updates.clone();
        updates
            .wait_for(Option::is_some)
            .await
            .map_or_else(|_| self.end_reason(), |end| end.unwrap_or(StreamEnd::Unavailable))
    }

    /// Cancel pending delivery on revocation and protect each enqueue poll
    /// with the same observations that gate access to the frame.
    ///
    /// # Errors
    /// The subscription was revoked or its stream ended first.
    pub async fn until_end<T>(&self, work: impl Future<Output = T>) -> Result<T, StreamEnd> {
        tokio::pin!(work);
        tokio::select! {
            biased;
            end = self.wait_end() => Err(end),
            result = poll_fn(|cx| {
                let state = self.bus.newest.0.lock().map_err(|_| StreamEnd::Camera)?;
                let active = state.reader(self.id).ok_or_else(|| self.end_reason())?;
                active.running.feed.while_live(|| work.as_mut().poll(cx))?.map(Ok)
            }) => result,
        }
    }

    #[must_use]
    pub fn end_reason(&self) -> StreamEnd {
        (*self.updates.borrow()).unwrap_or(StreamEnd::Unavailable)
    }

    /// Read again at the send tick: a newer frame may have replaced the one
    /// that woke the view, or the subscription may have been revoked.
    ///
    /// # Errors
    /// The subscription was revoked or its stream ended.
    pub fn latest(&mut self) -> Result<Option<(Arc<StreamFrame>, u64)>, StreamEnd> {
        self.read(false)
    }

    /// Recheck the frame after encoding it, before handing it to the event channel.
    ///
    /// # Errors
    /// The subscription was revoked or its stream ended.
    pub fn still_latest(&self, frame: &Arc<StreamFrame>) -> Result<bool, StreamEnd> {
        let newest = self.bus.newest(Duration::MAX);
        if let Some(end) = *self.updates.borrow() {
            return Err(end);
        }
        Ok(newest.as_ref().is_some_and(|newest| Arc::ptr_eq(newest, frame)))
    }

    fn read(&mut self, only_unread: bool) -> Result<Option<(Arc<StreamFrame>, u64)>, StreamEnd> {
        let mut state = self.bus.newest.0.lock().map_err(|_| StreamEnd::Camera)?;
        state.validate();
        let active = state.reader(self.id).ok_or_else(|| self.end_reason())?;
        let Some(latest) = &active.latest else { return Ok(None) };
        if latest.ordinal < self.seen || (only_unread && latest.ordinal == self.seen) {
            return Ok(None);
        }
        self.dropped += latest.ordinal.saturating_sub(self.seen).saturating_sub(1);
        self.seen = latest.ordinal;
        Ok(Some((latest.frame.clone(), active.revision)))
    }
}

impl Drop for FrameSub {
    fn drop(&mut self) {
        self.bus.leave(self.id);
    }
}

async fn forward(state: Weak<Mutex<State>>, revision: u64, mut feed: FeedWatch) {
    loop {
        let update = feed.frames.borrow_and_update().clone();
        if !publish(&state, revision, update) {
            return;
        }
        feed.changed().await;
    }
}

fn publish(state: &Weak<Mutex<State>>, revision: u64, (count, frame): FrameUpdate) -> bool {
    let Some(state) = state.upgrade() else { return false };
    let Ok(mut state) = state.lock() else { return false };
    state.validate();
    let Some(active) = state.active.as_mut().filter(|active| active.revision == revision) else {
        return false;
    };
    let ordinal = active.previous_frames + count;
    if let Some(frame) = frame
        && active.latest.as_ref().is_none_or(|latest| latest.ordinal != ordinal)
    {
        active.latest = Some(Published {
            frame,
            at: Instant::now(),
            ordinal,
        });
        active.updates.send_replace(None);
    }
    true
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod bus_tests;
