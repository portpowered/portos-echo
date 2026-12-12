//! One camera's live view on the Echo: its upstream session, opened once for
//! every subscriber, its fan-out and the frames its pages post. A supervisor
//! renews the session before the camera ends it and watches it die (the
//! connection failed, disconnected or closed, or no video for 10 s, as when
//! another viewer preempts it): a death reopens it once, swapped in like a
//! renewal so the pages stay. A failed reopen, a second death within 60 s or
//! a renewal that fails until the session lapses ends the pages. Trace rows
//! (`camera_stream.upstream`) carry steps, outcomes and times only.
use super::{
    Abort, Streams, frames,
    source::{Session, Source},
};
use echo_media::Fanout;
use echo_screen_server::StreamError;
use serde_json::json;
use std::sync::{Arc, Mutex, Weak};
use tokio::{
    sync::watch,
    time::{Duration, Instant},
};

/// Renew this long before the camera ends a session.
const RENEW_EARLY: Duration = Duration::from_secs(30);
/// After a failed renewal, try again this soon.
const RETRY: Duration = Duration::from_secs(15);
/// A renewal's or reopen's own bound, as a page's open has.
const START_TIMEOUT: Duration = Duration::from_secs(38);
/// Closing waits this long for an upstream that is still opening.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);
/// No video for this long: the upstream died.
const SILENCE: Duration = Duration::from_secs(10);
/// A reopened upstream that dies this soon is not reopened again.
const AGAIN: Duration = Duration::from_secs(60);

pub(super) struct Live {
    pub(super) endpoint: String,
    pub(super) fanout: Fanout,
    /// The newest frame its pages posted; `screen_camera_frame` reads `tool`.
    pub(super) frames: frames::Frames,
    pub(super) tool: Mutex<frames::Reader>,
    /// Locked while it opens, so two pages open it once.
    upstream: tokio::sync::Mutex<Option<Up>>,
}

struct Up {
    session: Session,
    _supervisor: Abort,
}

impl Live {
    pub(super) fn new(endpoint: &str) -> Arc<Self> {
        let frames = frames::Frames::default();
        Arc::new(Self {
            endpoint: endpoint.to_owned(),
            fanout: Fanout::default(),
            tool: Mutex::new(frames.reader()),
            frames,
            upstream: tokio::sync::Mutex::new(None),
        })
    }
}

/// When to renew a session that lasts `lasts`.
fn renewal(lasts: Duration) -> Duration {
    lasts.saturating_sub(RENEW_EARLY).max(RETRY)
}

fn ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn outcome(result: &Result<Session, StreamError>) -> &'static str {
    match result {
        Ok(_) => "opened",
        Err(StreamError::Timeout) => "timeout",
        Err(_) => "refused",
    }
}

impl Streams {
    /// Open `live`'s upstream unless it is open.
    pub(super) async fn upstream(&self, live: &Arc<Live>, source: &Arc<dyn Source>) -> Result<(), StreamError> {
        let mut up = live.upstream.lock().await;
        if up.is_some() {
            return Ok(());
        }
        let started = Instant::now();
        let opened = source.start(&live.endpoint, live.fanout.feed()).await;
        let fields = json!({ "step": "open", "outcome": outcome(&opened), "ms": ms(started) });
        self.trace("camera_stream.upstream", fields);
        let session = opened?;
        let watch = Watch::new(session.ended.clone(), session.lasts);
        let supervisor = tokio::spawn(supervise(self.me.clone(), Arc::downgrade(live), watch));
        *up = Some(Up {
            session,
            _supervisor: Abort::new(supervisor),
        });
        Ok(())
    }

    /// Close `live`'s upstream at the camera; `why` is traced. `own` when its
    /// supervisor closes it, which then runs on to the end.
    pub(super) async fn close(&self, live: &Live, why: &'static str, own: bool) {
        let Ok(mut up) = tokio::time::timeout(CLOSE_TIMEOUT, live.upstream.lock()).await else {
            return;
        };
        let Some(Up {
            session,
            _supervisor: supervisor,
        }) = up.take()
        else {
            return;
        };
        drop(up);
        if own {
            supervisor.detach();
        } else {
            drop(supervisor);
        }
        self.trace("camera_stream.upstream", json!({ "step": "close", "outcome": why }));
        if let Ok(source) = self.source() {
            source.stop(&live.endpoint, session).await;
        }
    }
}

/// The supervisor's view of the current session.
struct Watch {
    ended: watch::Receiver<bool>,
    renew_at: Instant,
    lapses_at: Instant,
    /// When a death last reopened the upstream.
    reopened: Option<Instant>,
}

impl Watch {
    fn new(ended: watch::Receiver<bool>, lasts: Duration) -> Self {
        let now = Instant::now();
        Self {
            ended,
            renew_at: now + renewal(lasts),
            lapses_at: now + lasts,
            reopened: None,
        }
    }

    fn fresh(&mut self, (ended, lasts): (watch::Receiver<bool>, Duration)) {
        let reopened = self.reopened;
        *self = Self {
            reopened,
            ..Self::new(ended, lasts)
        };
    }
}

enum Wake {
    Renew,
    Died,
}

/// Until the camera's connection ends; never when it cannot tell.
async fn died(ended: &mut watch::Receiver<bool>) {
    if ended.wait_for(|ended| *ended).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn supervise(streams: Weak<Streams>, live: Weak<Live>, mut watch: Watch) {
    loop {
        let Some(fanout) = live.upgrade().map(|live| live.fanout.clone()) else {
            return;
        };
        let wake = tokio::select! {
            () = tokio::time::sleep_until(watch.renew_at) => Wake::Renew,
            () = died(&mut watch.ended) => Wake::Died,
            () = fanout.silent(SILENCE) => Wake::Died,
        };
        let (Some(streams), Some(live)) = (streams.upgrade(), live.upgrade()) else {
            return;
        };
        let end = match wake {
            Wake::Renew => renewed(&streams, &live, &mut watch).await,
            Wake::Died => reopened(&streams, &live, &mut watch).await,
        };
        if let Some(reason) = end {
            streams.end_live(&live, reason).await;
            return;
        }
    }
}

/// Renew the session; the pages end once renewals failed until it lapses.
async fn renewed(streams: &Streams, live: &Live, watch: &mut Watch) -> Option<&'static str> {
    match restart(streams, live, "renew").await {
        Ok(fresh) => watch.fresh(fresh),
        Err(()) if Instant::now() + RETRY < watch.lapses_at => watch.renew_at = Instant::now() + RETRY,
        Err(()) => return Some("expired"),
    }
    None
}

/// The upstream died: its frames go, and it reopens once.
async fn reopened(streams: &Streams, live: &Live, watch: &mut Watch) -> Option<&'static str> {
    live.frames.clear();
    streams.trace("camera_stream.upstream", json!({ "step": "died" }));
    if watch.reopened.is_some_and(|at| at.elapsed() < AGAIN) {
        return Some("preempted");
    }
    // One reopen per death: a failed one ends the pages.
    let Ok(fresh) = restart(streams, live, "reopen").await else {
        return Some("error");
    };
    watch.fresh(fresh);
    watch.reopened = Some(Instant::now());
    None
}

/// A new session swapped in for the current one, which ends at the camera.
async fn restart(streams: &Streams, live: &Live, step: &str) -> Result<(watch::Receiver<bool>, Duration), ()> {
    let source = streams.source().map_err(|_| ())?;
    let started = Instant::now();
    let fresh = match tokio::time::timeout(START_TIMEOUT, source.start(&live.endpoint, live.fanout.feed())).await {
        Ok(fresh) => fresh,
        Err(_) => Err(StreamError::Timeout),
    };
    let fields = json!({ "step": step, "outcome": outcome(&fresh), "ms": ms(started) });
    streams.trace("camera_stream.upstream", fields);
    let fresh = fresh.map_err(|_| ())?;
    let next = (fresh.ended.clone(), fresh.lasts);
    // Closed meanwhile: the fresh session goes too.
    let (old, closed) = match live.upstream.lock().await.as_mut() {
        Some(up) => (std::mem::replace(&mut up.session, fresh), false),
        None => (fresh, true),
    };
    let endpoint = live.endpoint.clone();
    // Stopped apart from the supervisor, which closing the live view aborts.
    tokio::spawn(async move { source.stop(&endpoint, old).await });
    if closed { Err(()) } else { Ok(next) }
}
