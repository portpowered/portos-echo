//! The simulated clock's receipt of what the voice, the screen and the call
//! wrote while scenario time stood still. Receipts exist only inside the
//! guarded clock owner's task-local scope. The driver, `bridge_clock`, stays in
//! `echo-bridge`; the receipt sits here, below everything that writes it
//! (ADR 0056).
use crate::Error;
use echo_screen_contract::UiState;
use echo_screen_server::ScreenServer;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    future::Future,
    sync::{Arc, Mutex, Weak},
    task::Poll,
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, oneshot, watch},
    time::Instant,
};

tokio::task_local! {
    pub static CURRENT: Context;
}

type Request = oneshot::Sender<()>;

#[derive(Clone)]
pub struct Context(Arc<Shared>);

struct Shared {
    start: Instant,
    state: Mutex<State>,
    changed: Notify,
    /// Set once the last clock control has arrived (`bridge_clock::finish`).
    ended: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    submitted: u64,
    written: u64,
    sources: VecDeque<&'static str>,
    failed: bool,
    pcm: Vec<Value>,
    states: Vec<Value>,
    voice: Weak<mpsc::UnboundedSender<Request>>,
    publisher: Weak<mpsc::UnboundedSender<Request>>,
    publisher_registered: bool,
    screen: Weak<ScreenServer>,
}

pub struct VoiceDrain {
    _keep: Arc<mpsc::UnboundedSender<Request>>,
    receive: mpsc::UnboundedReceiver<Request>,
}

impl VoiceDrain {
    /// A successful terminal owner has no work left to drain. A dropped or
    /// cancelled owner deliberately leaves its pending requests unacknowledged.
    pub fn finish(mut self) {
        self.receive.close();
        while let Ok(request) = self.receive.try_recv() {
            let _ = request.send(());
        }
    }

    /// Polled only after due timers and ready voice work, never before them.
    pub async fn acknowledge(&mut self) {
        if let Some(request) = self.receive.recv().await {
            let _ = request.send(());
        }
    }
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

impl Context {
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            start: Instant::now(),
            state: Mutex::default(),
            changed: Notify::new(),
            ended: watch::channel(false).0,
        }))
    }

    /// No clock control can arrive any more: scenario time has stopped for good.
    pub fn end(&self) {
        self.0.ended.send_modify(|ended| *ended = true);
    }

    /// Completes once scenario time has stopped. Cleanup then runs on resumed
    /// host time, so a scenario deadline still pending must never come due.
    pub async fn ended(&self) {
        let mut ended = self.0.ended.subscribe();
        let _ = ended.wait_for(|ended| *ended).await;
    }

    pub fn current() -> Option<Self> {
        CURRENT.try_with(Clone::clone).ok()
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn voice(&self) -> Result<VoiceDrain, Error> {
        let (send, receive) = mpsc::unbounded_channel();
        let send = Arc::new(send);
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        if state.voice.upgrade().is_some() {
            return Err(Error::Control);
        }
        state.voice = Arc::downgrade(&send);
        Ok(VoiceDrain { _keep: send, receive })
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn screen(&self, server: &Arc<ScreenServer>) -> Result<(), Error> {
        self.0.state.lock().map_err(|_| Error::Control)?.screen = Arc::downgrade(server);
        Ok(())
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn publisher(&self) -> Result<VoiceDrain, Error> {
        let (send, receive) = mpsc::unbounded_channel();
        let send = Arc::new(send);
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        if state.publisher.upgrade().is_some() {
            return Err(Error::Control);
        }
        state.publisher = Arc::downgrade(&send);
        state.publisher_registered = true;
        Ok(VoiceDrain { _keep: send, receive })
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn submitted(&self, source: &'static str) -> Result<(), Error> {
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        if !matches!(source, "reply" | "earcon" | "clip") || state.sources.len() >= 8192 {
            return Err(Error::Control);
        }
        state.submitted = state.submitted.checked_add(1).ok_or(Error::Control)?;
        state.sources.push_back(source);
        Ok(())
    }

    /// Only a settled cut can discard its owner's accepted, unwritten suffix:
    /// the earcon's, or a reply generation's retired by a barge.
    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn discarded(&self, source: &'static str, count: u64) -> Result<(), Error> {
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        let pending = state.submitted.checked_sub(state.written).ok_or(Error::Control)?;
        let size = usize::try_from(count).map_err(|_| Error::Control)?;
        let owned = |owner| owner == source || (source == "reply" && owner == "clip");
        if count > pending || state.sources.iter().rev().take(size).any(|owner| !owned(*owner)) {
            return Err(Error::Control);
        }
        for _ in 0..count {
            if !state.sources.pop_back().is_some_and(owned) {
                return Err(Error::Control);
            }
            state.submitted = state.submitted.checked_sub(1).ok_or(Error::Control)?;
        }
        self.0.changed.notify_one();
        Ok(())
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn projected(&self, projected: &UiState) -> Result<(), Error> {
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        if state.states.len() >= 8192 {
            return Err(Error::Control);
        }
        state.states.push(json!({"epoch_ms":self.epoch()?, "state":projected}));
        Ok(())
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub fn wrote(&self, frame: &[u8]) -> Result<(), Error> {
        let samples = frame.as_chunks::<2>().0;
        let nonzero = samples
            .iter()
            .filter(|sample| i16::from_le_bytes(**sample) != 0)
            .count();
        let audible = samples
            .iter()
            .filter(|sample| i16::from_le_bytes(**sample).unsigned_abs() > 64)
            .count();
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        if state.pcm.len() >= 8192 {
            return Err(Error::Control);
        }
        state.written = state.written.checked_add(1).ok_or(Error::Control)?;
        state.pcm.push(json!({"epoch_ms":self.epoch()?, "pcm_bytes":frame.len(),
            "nonzero_samples":nonzero,"audible_samples":audible}));
        self.0.changed.notify_one();
        Ok(())
    }

    pub fn failed(&self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.failed = true;
        }
        self.0.changed.notify_one();
    }

    fn epoch(&self) -> Result<u64, Error> {
        Instant::now()
            .duration_since(self.0.start)
            .as_millis()
            .try_into()
            .map_err(|_| Error::Control)
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub async fn drain(&self) -> Result<(), Error> {
        loop {
            self.drain_pass().await?;
            let before = {
                let state = self.0.state.lock().map_err(|_| Error::Control)?;
                (state.submitted, state.states.len())
            };
            let voice = self.0.state.lock().map_err(|_| Error::Control)?.voice.upgrade();
            if let Some(voice) = voice {
                let (send, receive) = oneshot::channel();
                voice.send(send).map_err(|_| Error::Control)?;
                receive.await.map_err(|_| Error::Control)?;
            }
            let state = self.0.state.lock().map_err(|_| Error::Control)?;
            if state.failed || state.written > state.submitted {
                return Err(Error::Control);
            }
            if before == (state.submitted, state.states.len()) && state.written == state.submitted {
                return Ok(());
            }
        }
    }

    async fn drain_pass(&self) -> Result<(), Error> {
        let voice = self.0.state.lock().map_err(|_| Error::Control)?.voice.upgrade();
        if let Some(voice) = voice {
            let (send, receive) = oneshot::channel();
            voice.send(send).map_err(|_| Error::Control)?;
            receive.await.map_err(|_| Error::Control)?;
        }
        let publisher = {
            let state = self.0.state.lock().map_err(|_| Error::Control)?;
            let publisher = state.publisher.upgrade();
            if state.publisher_registered && publisher.is_none() {
                return Err(Error::Control);
            }
            publisher
        };
        if let Some(publisher) = publisher {
            let (send, receive) = oneshot::channel();
            publisher.send(send).map_err(|_| Error::Control)?;
            receive.await.map_err(|_| Error::Control)?;
        }
        loop {
            let changed = self.0.changed.notified();
            {
                let state = self.0.state.lock().map_err(|_| Error::Control)?;
                if state.failed || state.written > state.submitted {
                    return Err(Error::Control);
                }
                if state.written == state.submitted {
                    break;
                }
            }
            changed.await;
        }
        let screen = self
            .0
            .state
            .lock()
            .map_err(|_| Error::Control)?
            .screen
            .upgrade()
            .ok_or(Error::Control)?;
        screen
            .flush(Instant::now() + Duration::from_secs(5))
            .await
            .map_err(|_| Error::Control)
    }

    /// # Errors
    /// `Error::Control` when the receipt's state is poisoned or the step breaks the receipt's contract.
    pub async fn advance(&self, milliseconds: u64) -> Result<Value, Error> {
        self.drain().await?;
        let duration = Duration::from_millis(milliseconds);
        Instant::now().checked_add(duration).ok_or(Error::Control)?;
        tokio::time::advance(duration).await;
        self.drain().await?;
        let mut state = self.0.state.lock().map_err(|_| Error::Control)?;
        let mut pcm = std::mem::take(&mut state.pcm);
        if pcm.len() != state.sources.len() {
            return Err(Error::Control);
        }
        for row in &mut pcm {
            row["source"] = json!(state.sources.pop_front().ok_or(Error::Control)?);
        }
        Ok(json!({"event":"bridge.clock_advanced", "milliseconds":milliseconds,
            "epoch_ms":self.epoch()?, "pcm":pcm,
            "states":std::mem::take(&mut state.states)}))
    }
}

/// Voice-owner test seam: the production receipt without its proxy or bridge.
#[cfg(any(test, feature = "fake"))]
impl Context {
    #[must_use]
    pub fn for_voice_test() -> Self {
        Self::new()
    }

    pub async fn owning<F: Future>(&self, owner: F) -> F::Output {
        CURRENT.scope(self.clone(), owner).await
    }

    /// # Errors
    /// `Error::Control` when the step is not acknowledged within a second or breaks the receipt's contract.
    pub async fn next_step(&self) -> Result<Value, Error> {
        bounded(self.advance(0), Duration::from_secs(1)).await
    }
}

/// Paused Tokio deadlines cannot bound a missing clock-step acknowledgement.
/// This watchdog never changes logical time and never converts timeout to success.
/// # Errors
/// `Error::Control` when `limit` passes on the host clock first; otherwise the future's own error.
#[allow(clippy::disallowed_methods, reason = "Existing host time")]
pub async fn bounded<T>(future: impl Future<Output = Result<T, Error>>, limit: Duration) -> Result<T, Error> {
    let start = std::time::Instant::now();
    tokio::pin!(future);
    std::future::poll_fn(|cx| {
        if start.elapsed() >= limit {
            return Poll::Ready(Err(Error::Control));
        }
        let result = future.as_mut().poll(cx);
        if result.is_pending() {
            cx.waker().wake_by_ref();
        }
        result
    })
    .await
}

/// Runs `future` with paused time moving only on explicit controls. While a
/// blocking task is in flight the current-thread runtime never auto-advances
/// paused time, so one held blocking task pins the clock and the runtime still
/// parks on its I/O and wakers, instead of a driver that is always ready and
/// keeps a core busy.
pub async fn drive<F: Future>(future: F) -> F::Output {
    let (release, released) = std::sync::mpsc::channel::<()>();
    let pin = tokio::task::spawn_blocking(move || {
        let _ = released.recv();
    });
    let output = future.await;
    drop(release);
    let _ = pin.await;
    output
}
