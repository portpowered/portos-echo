//! The call's camera uplink: one `sendonly` H.264 stream beside the audio.
//! Units wait in a short queue of their own and enter the connection's shared
//! send path a few packets at a time, so audio never waits behind a picture.
use crate::{Error, PeerState, media_queue::Queue, media_state::Shared};
use std::{
    future::Future,
    num::NonZeroUsize,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};

mod answer;
mod packets;
mod track;

pub(crate) use answer::read as read_answer;
pub(crate) use track::{register, run, track};

#[cfg(test)]
mod tests;

/// The largest access unit sent. A larger one counts as a unit the queue could not hold.
pub const MAX_ACCESS_UNIT: usize = 512 * 1024;

/// Video packets the connection's shared send path may hold at once: the most
/// an audio packet ever finds ahead of it.
const WINDOW: usize = 16;

/// Offer the camera as live video ([`PeerConfig::video`](crate::PeerConfig::video)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoUplink {
    /// Access units that may wait to be sent, 1 to 64.
    pub queue_units: NonZeroUsize,
}

impl Default for VideoUplink {
    /// Four units: 133 ms at 30 fps.
    fn default() -> Self {
        Self {
            queue_units: NonZeroUsize::new(4).unwrap_or(NonZeroUsize::MIN),
        }
    }
}

/// One encoded picture in Annex-B form (each NAL unit behind a start code).
/// A keyframe unit must hold its SPS and PPS too: nothing else sends them.
/// Not `Debug`: a picture never reaches a trace.
#[derive(Clone)]
pub struct AccessUnit {
    pub data: Vec<u8>,
    /// When the camera took the picture, on any steady clock. Only differences
    /// count, so a pause in sending needs nothing special.
    pub captured: Duration,
    pub keyframe: bool,
}

/// What became of one [`VideoChannel::send_unit`].
///
/// When units come faster than they leave, the queue fills. The unit that finds
/// it full empties it, and `dropped` counts that unit and every one it emptied:
/// above zero means *slow the camera down*. That unit is then refused too,
/// unless it is a keyframe, which takes the emptied queue. After a refusal every
/// unit up to the next keyframe is also refused, with `dropped` at zero, because
/// the far side could not decode it; so one overload is reported once. While
/// `queued` is false, ask the encoder for a keyframe to end the gap early.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSent {
    /// This unit will be sent.
    pub queued: bool,
    /// Units this call dropped because the queue was full.
    pub dropped: usize,
}

/// What the remote's answer said about the offered video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoState {
    /// No answer yet.
    Offered,
    Accepted,
    /// The call goes on with audio only, for its whole life.
    Rejected,
}

/// Resolves true when the remote wants a keyframe, false once the peer ended.
pub type KeyframeWait = Pin<Box<dyn Future<Output = bool> + Send>>;

/// The call's camera uplink. Shares the peer's lifetime, never keeps it alive.
pub trait VideoChannel: Send + Sync {
    fn state(&self) -> VideoState;

    /// Queue one access unit. Never blocks, and never delays audio. The first
    /// unit, and the first after a refusal or [`stop`](Self::stop), must be a keyframe.
    /// # Errors
    /// `NotConnected` before readiness, `State` once the answer rejected the
    /// video, or the peer's failure/Closed.
    fn send_unit(&self, unit: AccessUnit) -> Result<VideoSent, Error>;

    /// Forget the units still queued and refuse any until the next keyframe:
    /// for a closed shutter, mute or the end of a run. Sending resumes with a
    /// keyframe, at the right time however long the gap was.
    fn stop(&self);

    /// The next keyframe request (PLI or FIR) from the remote. Requests that
    /// come while nobody waits count as one. For one waiter at a time.
    fn keyframe_wanted(&self) -> KeyframeWait;
}

/// The uplink's state, shared by the caller's channel, the sending task and the
/// interceptor that sees the connection's packets.
pub(crate) struct Lane {
    pub(crate) ssrc: u32,
    queue: Queue<AccessUnit>,
    /// Refusing units until a keyframe comes.
    waiting: Mutex<bool>,
    /// The payload type the answer took, `None` when it rejected the video.
    answer: OnceLock<Option<u8>>,
    keyframe: Notify,
    window: Semaphore,
}

impl Lane {
    pub(crate) fn new(config: VideoUplink) -> Self {
        Self {
            ssrc: rand::random(),
            queue: Queue::new(config.queue_units.get()),
            waiting: Mutex::new(true),
            answer: OnceLock::new(),
            keyframe: Notify::new(),
            window: Semaphore::new(WINDOW),
        }
    }

    pub(crate) fn answered(&self, payload: Option<u8>) {
        let _ = self.answer.set(payload);
    }

    pub(crate) fn request_keyframe(&self) {
        self.keyframe.notify_one();
    }

    /// The connection took one of our packets out of its shared send path.
    pub(crate) fn passed(&self) {
        self.window.add_permits(1);
    }

    pub(crate) fn close(&self) {
        self.queue.close();
        self.keyframe.notify_one();
    }

    fn state(&self) -> VideoState {
        match self.answer.get() {
            None => VideoState::Offered,
            Some(Some(_)) => VideoState::Accepted,
            Some(None) => VideoState::Rejected,
        }
    }

    fn admit(&self, unit: AccessUnit) -> VideoSent {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if *waiting && !unit.keyframe {
            return VideoSent {
                queued: false,
                dropped: 0,
            };
        }
        let fits = unit.data.len() <= MAX_ACCESS_UNIT;
        let mut dropped = 0;
        if !fits || self.queue.is_full() {
            dropped = self.queue.discard();
            if !fits || !unit.keyframe {
                *waiting = true;
                return VideoSent {
                    queued: false,
                    dropped: dropped + 1,
                };
            }
        }
        *waiting = false;
        self.queue.push(unit);
        VideoSent { queued: true, dropped }
    }

    fn stop(&self) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        *waiting = true;
        self.queue.discard();
    }
}

/// The caller's handle; it holds the shared state, never the connection.
pub(crate) struct Channel {
    pub(crate) shared: Arc<Shared>,
    pub(crate) lane: Arc<Lane>,
}

impl VideoChannel for Channel {
    fn state(&self) -> VideoState {
        self.lane.state()
    }

    fn send_unit(&self, unit: AccessUnit) -> Result<VideoSent, Error> {
        self.shared.check()?;
        if *self.shared.state.borrow() != PeerState::Connected {
            return Err(Error::NotConnected);
        }
        if self.lane.state() != VideoState::Accepted {
            return Err(Error::State);
        }
        Ok(self.lane.admit(unit))
    }

    fn stop(&self) {
        self.lane.stop();
    }

    fn keyframe_wanted(&self) -> KeyframeWait {
        let (shared, lane) = (self.shared.clone(), self.lane.clone());
        Box::pin(async move {
            if shared.check().is_err() {
                return false;
            }
            lane.keyframe.notified().await;
            shared.check().is_ok()
        })
    }
}
