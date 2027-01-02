//! One audio player per paired display. Only its current event stream receives
//! commands. Dropping the stream releases the media source and all receipts.
pub(crate) mod http;
mod playlist;
mod relay;
#[cfg(test)]
mod tests;
mod uri;

use crate::screen_core::Publication;
use echo_contracts::endpoint::media::{Command, Playback, SourceType, State};
use serde::Deserialize;
use serde_json::json;
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
pub use uri::valid_uri;

type Result<T> = std::result::Result<T, &'static str>;
type Reply = oneshot::Sender<Result<Playback>>;
type Screen = mpsc::WeakSender<Publication>;

#[derive(Clone)]
pub struct Player {
    inner: Arc<Mutex<Inner>>,
    state: watch::Sender<Playback>,
}

#[derive(Default)]
struct Inner {
    screen: Option<Screen>,
    track: Option<Track>,
}

struct Track {
    source: Arc<relay::Source>,
    id: String,
    sequence: u64,
    target: State,
    receipt: Option<Reply>,
}

impl Drop for Track {
    fn drop(&mut self) {
        self.source.cancel();
    }
}

pub(crate) struct Binding(Player);

impl Drop for Binding {
    fn drop(&mut self) {
        self.0.disconnect();
    }
}

struct Pending(Player, String);

impl Drop for Pending {
    fn drop(&mut self) {
        // A cancelled or timed-out caller must not start a track later.
        let mut inner = self.0.lock();
        if inner
            .track
            .as_ref()
            .is_some_and(|track| track.id == self.1 && track.receipt.is_some())
        {
            if let Some(tx) = inner.screen.as_ref().and_then(Screen::upgrade) {
                let body = json!({"id": self.1, "command": {"action":"cancel"}});
                let _ = tx.try_send(Publication::Playback(body.to_string().into()));
            }
            inner.track = None;
            self.0.publish(Playback {
                state: State::Error,
                ..Playback::default()
            });
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Report {
    id: String,
    sequence: u64,
    state: State,
    position_ms: u64,
    error: Option<Failure>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Failure {
    NotReady,
    NotSupported,
    Timeout,
}

impl crate::ScreenServer {
    /// The player attached to this display's authenticated event stream.
    #[must_use]
    pub fn player(&self) -> Player {
        self.player.clone()
    }
}

impl Player {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::default(),
            state: watch::channel(Playback::default()).0,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn bind(&self, screen: Screen) -> Option<Binding> {
        let mut inner = self.lock();
        if inner.screen.is_some() {
            return None;
        }
        inner.screen = Some(screen);
        Some(Binding(self.clone()))
    }

    pub(crate) fn disconnect(&self) {
        let mut inner = self.lock();
        *inner = Inner::default();
        self.publish(Playback::default());
    }

    /// Current state and observed changes, including local touch controls and
    /// natural completion. A command alone never declares audio to be playing.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<Playback> {
        self.state.subscribe()
    }

    fn publish(&self, next: Playback) {
        self.state.send_if_modified(|old| {
            if *old == next {
                return false;
            }
            *old = next;
            true
        });
    }

    /// Ask the paired display to act, and await its matching acknowledgement.
    ///
    /// # Errors
    /// Returns a fixed endpoint error code on invalid input, contention,
    /// unsupported media, a lost screen or a missing acknowledgement.
    pub async fn command(&self, command: Command) -> Result<Playback> {
        let (reply, answer) = oneshot::channel();
        // The Show's native HLS player can buffer several segments before
        // the first time update. Leave room within the 10 s gateway window
        // for both the display's 8 s timeout and the reply to Port OS.
        let limit = if matches!(command, Command::PlayUri { .. } | Command::Play) {
            Duration::from_millis(8500)
        } else {
            Duration::from_millis(5500)
        };
        let _pending = self.dispatch(command, reply)?;
        tokio::time::timeout(limit, answer)
            .await
            .map_err(|_| "TIMEOUT")?
            .map_err(|_| "NOT_READY")?
    }

    fn dispatch(&self, mut command: Command, reply: Reply) -> Result<Pending> {
        let mut inner = self.lock();
        let screen = inner.screen.as_ref().and_then(Screen::upgrade).ok_or("NOT_READY")?;
        if inner.track.as_ref().is_some_and(|t| t.receipt.is_some()) && command != Command::Stop {
            return Err("BUSY");
        }
        let next = prepare(&mut command)?;
        if next.is_none() && inner.track.is_none() && command != Command::Stop {
            return Err("NOT_READY");
        }
        let id = nonce();
        let permit = screen.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Closed(()) => "NOT_READY",
            mpsc::error::TrySendError::Full(()) => "BUSY",
        })?;
        let wire = json!({"id": id, "command": command}).to_string();
        if let Some((source, playback)) = next {
            inner.track = Some(Track {
                source,
                id: id.clone(),
                sequence: 0,
                target: State::Playing,
                receipt: Some(reply),
            });
            self.publish(playback);
        } else if let Some(track) = inner.track.as_mut() {
            track.sequence = 0;
            track.id.clone_from(&id);
            track.target = match command {
                Command::Stop => State::Stopped,
                Command::Pause => State::Paused,
                _ => State::Playing,
            };
            track.receipt = Some(reply);
        } else {
            // An error releases its source immediately, but the display keeps
            // the explanation until the user dismisses it or a stop arrives.
            if self.state.borrow().state == State::Error {
                permit.send(Publication::Playback(wire.into()));
            }
            let _ = reply.send(Ok(Playback::default()));
            self.publish(Playback::default());
            return Ok(Pending(self.clone(), id));
        }
        permit.send(Publication::Playback(wire.into()));
        Ok(Pending(self.clone(), id))
    }

    fn report(&self, report: &Report) -> bool {
        let mut inner = self.lock();
        let Some(track) = inner.track.as_mut() else {
            return false;
        };
        let mut next = self.state.borrow().clone();
        if report.id != track.id
            || report.sequence <= track.sequence
            || report.position_ms > 9_007_199_254_740_991
            || report.error.is_some() != (report.state == State::Error)
            || (report.state == State::Playing && report.position_ms <= next.position_ms.unwrap_or(0))
        {
            return false;
        }
        track.sequence = report.sequence;
        next.state = report.state;
        let ended = matches!(report.state, State::Stopped | State::Error);
        if ended {
            next.title = None;
            next.position_ms = None;
        } else {
            next.position_ms = Some(report.position_ms);
        }
        self.publish(next.clone());
        if report.state != State::Loading
            && let Some(reply) = track.receipt.take()
        {
            let answer = match report.error {
                Some(Failure::NotSupported) => Err("NOT_SUPPORTED"),
                Some(Failure::Timeout) => Err("TIMEOUT"),
                None if report.state == track.target => Ok(next),
                _ => Err("NOT_READY"),
            };
            let _ = reply.send(answer);
        }
        if ended {
            inner.track = None;
        }
        true
    }
}

fn nonce() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

// Replace the external URI before serialization. Signed query strings and
// redirect targets never enter a screen event, report, diagnostic or label.
fn prepare(command: &mut Command) -> Result<Option<(Arc<relay::Source>, Playback)>> {
    let Command::PlayUri {
        uri,
        title,
        source_type,
        offset_in_milliseconds,
    } = command
    else {
        return Ok(None);
    };
    if title.as_ref().is_some_and(|text| {
        text.trim().is_empty()
            || text.chars().count() > 256
            || text.chars().any(char::is_control)
            || text.contains("://")
    }) || (*source_type == SourceType::LiveStream && *offset_in_milliseconds != 0)
        || *offset_in_milliseconds > i32::MAX as u64
    {
        return Err("INVALID_REQUEST");
    }
    let source = Arc::new(relay::Source::new(uri::parse(uri).ok_or("INVALID_REQUEST")?));
    *uri = source.path();
    Ok(Some((
        source,
        Playback {
            state: State::Loading,
            title: title.as_deref().map(|text| text.trim().to_owned()),
            position_ms: Some(*offset_in_milliseconds),
        },
    )))
}
