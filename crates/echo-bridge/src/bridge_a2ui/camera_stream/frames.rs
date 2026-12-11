//! A live view's frames on the Echo: one owner (its pages' posts) keeps the
//! single newest frame; any number of readers take it independently and each
//! counts the frames it never saw, as the camera frame bus does
//! (`bridge_endpoint::snapshot::bus`). The bus starts and paces a native feed;
//! here the page pushes frames at its own pace, so this is a sibling, not a
//! `FrameSource`. Frames stay in memory and end with their camera's live view.
use echo_screen_server::Bytes;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::time::{Duration, Instant};

#[derive(Default)]
struct State {
    /// Frames published so far, across sessions: a reader's position.
    ordinal: u64,
    latest: Option<(Bytes, Instant)>,
}

/// The newest frame of the live view, shared by its owner and its readers.
#[derive(Clone, Default)]
pub(crate) struct Frames {
    state: Arc<Mutex<State>>,
}

impl Frames {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The owner keeps `jpeg` as the newest frame, replacing the last.
    pub(super) fn publish(&self, jpeg: Bytes) {
        let mut state = self.state();
        state.ordinal += 1;
        state.latest = Some((jpeg, Instant::now()));
    }

    /// The camera's upstream died: no frame until a page posts the next.
    pub(super) fn clear(&self) {
        self.state().latest = None;
    }

    /// A new reader; it may take the newest frame without owing drops on older ones.
    pub(crate) fn reader(&self) -> Reader {
        let seen = self.state().ordinal.saturating_sub(1);
        Reader {
            frames: self.clone(),
            seen,
            dropped: 0,
        }
    }
}

/// One reader of the live view's frames.
pub(crate) struct Reader {
    frames: Frames,
    seen: u64,
    dropped: u64,
}

impl Reader {
    /// The newest frame and its age, at most `max_age` old, read or not; frames
    /// published since this reader's last read and never seen count as dropped.
    pub(crate) fn newest(&mut self, max_age: Duration) -> Option<(Bytes, Duration)> {
        let state = self.frames.state();
        let (jpeg, at) = state.latest.as_ref()?;
        let age = at.elapsed();
        if age > max_age {
            return None;
        }
        if state.ordinal > self.seen {
            self.dropped += state.ordinal - self.seen - 1;
            self.seen = state.ordinal;
        }
        Some((jpeg.clone(), age))
    }

    /// Frames published that this reader never took.
    #[cfg(test)]
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }
}
