//! Media peers the tests steer. A poisoned lock is a media `State` error, never a panic.
use echo_media::{DropCounts, MediaPeer, PcmFrame, PeerConfig, PeerState, Renewal, SetupObserver};
use std::{
    collections::VecDeque,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::{Notify, mpsc, watch};

/// What a [`Controlled`] peer was asked, and the gates and errors that steer it.
pub struct State {
    pub states: watch::Sender<PeerState>,
    pub sent: Mutex<Vec<PcmFrame>>,
    pub answers: Mutex<Vec<String>>,
    pub offers: AtomicUsize,
    pub offer_gate: Mutex<Option<Arc<Notify>>>,
    pub offer_error: Mutex<Option<echo_media::Error>>,
    pub closes: AtomicUsize,
    pub resets: AtomicUsize,
    pub reset_gate: Mutex<Option<Arc<Notify>>>,
    pub observer: Mutex<Option<SetupObserver>>,
    pub applied: Notify,
    pub ready: bool,
    pub answer_error: Option<echo_media::Error>,
}

/// A peer that offers `fixture-offer`, connects on its answer when `ready`, and receives
/// the frames its sender queues.
pub struct Controlled {
    state: Arc<State>,
    audio: mpsc::Receiver<PcmFrame>,
}

/// A [`Controlled`] peer, its shared [`State`] and the sender of its received frames.
#[must_use]
pub fn peer(ready: bool, answer_error: Option<echo_media::Error>) -> (Controlled, Arc<State>, mpsc::Sender<PcmFrame>) {
    let (states, _) = watch::channel(PeerState::New);
    let state = Arc::new(State {
        states,
        sent: Mutex::default(),
        answers: Mutex::default(),
        offers: AtomicUsize::new(0),
        offer_gate: Mutex::default(),
        offer_error: Mutex::default(),
        closes: AtomicUsize::new(0),
        resets: AtomicUsize::new(0),
        reset_gate: Mutex::default(),
        observer: Mutex::default(),
        applied: Notify::new(),
        ready,
        answer_error,
    });
    let (tx, audio) = mpsc::channel(4);
    (
        Controlled {
            state: state.clone(),
            audio,
        },
        state,
        tx,
    )
}

impl MediaPeer for Controlled {
    fn create(_: PeerConfig) -> impl Future<Output = Result<Self, echo_media::Error>> {
        std::future::ready(Err(echo_media::Error::InvalidConfig))
    }
    async fn offer(&self) -> Result<String, echo_media::Error> {
        self.state.offers.fetch_add(1, Ordering::SeqCst);
        self.state.states.send_replace(PeerState::Connecting);
        let gate = self
            .state
            .offer_gate
            .lock()
            .map_err(|_| echo_media::Error::State)?
            .clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        if let Some(error) = *self.state.offer_error.lock().map_err(|_| echo_media::Error::State)? {
            return Err(error);
        }
        Ok("fixture-offer".into())
    }
    fn apply_answer(&self, sdp: &str) -> impl Future<Output = Result<(), echo_media::Error>> {
        match self.state.answers.lock() {
            Ok(mut answers) => answers.push(sdp.into()),
            Err(_) => return std::future::ready(Err(echo_media::Error::State)),
        }
        if let Some(error) = self.state.answer_error {
            return std::future::ready(Err(error));
        }
        self.state.applied.notify_one();
        if self.state.ready {
            self.state.states.send_replace(PeerState::Connected);
        }
        std::future::ready(Ok(()))
    }
    fn observe_setup(&self, observer: SetupObserver) -> Result<(), echo_media::Error> {
        let mut stored = self.state.observer.lock().map_err(|_| echo_media::Error::State)?;
        if stored.is_some() {
            return Err(echo_media::Error::State);
        }
        *stored = Some(observer);
        Ok(())
    }
    fn states(&self) -> watch::Receiver<PeerState> {
        self.state.states.subscribe()
    }
    fn send(&self, frame: PcmFrame) -> Result<(), echo_media::Error> {
        if *self.state.states.borrow() != PeerState::Connected {
            return Err(echo_media::Error::NotConnected);
        }
        self.state
            .sent
            .lock()
            .map_err(|_| echo_media::Error::State)?
            .push(frame);
        Ok(())
    }
    async fn recv(&mut self) -> Result<Option<PcmFrame>, echo_media::Error> {
        Ok(self.audio.recv().await)
    }
    async fn reset_receive(&mut self) -> Result<(), echo_media::Error> {
        let gate = self
            .state
            .reset_gate
            .lock()
            .map_err(|_| echo_media::Error::State)?
            .clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        while self.audio.try_recv().is_ok() {}
        self.state.resets.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn dropped_frames(&self) -> DropCounts {
        DropCounts::default()
    }
    fn close(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        self.state.closes.fetch_add(1, Ordering::SeqCst);
        self.state.states.send_replace(PeerState::Closed);
        std::future::ready(Ok(()))
    }
}

/// A voice's media: connects on its answer and yields only queued frames;
/// renews once into its spare, whose offer is `retry-offer`.
pub struct Voice {
    pub states: watch::Sender<PeerState>,
    audio: mpsc::Receiver<PcmFrame>,
    spare: Mutex<Option<Box<Voice>>>,
    /// Notified instead of connecting when the answer is applied.
    pub held_answer: Option<Arc<Notify>>,
    /// The voice's data channel, when the test gives it one.
    pub events: Option<Arc<dyn echo_media::EventChannel>>,
    /// The voice's video track, when the test gives it one.
    pub video: Option<Arc<dyn echo_media::VideoChannel>>,
}

/// A data channel holding the events the server sent, taken in order.
#[derive(Default)]
pub struct Received(pub Mutex<VecDeque<String>>);

impl echo_media::EventChannel for Received {
    fn max_message(&self) -> usize {
        echo_media::DEFAULT_MAX_MESSAGE
    }
    fn send_event(&self, _: String) -> echo_media::EventFuture {
        Box::pin(std::future::ready(Ok(true)))
    }
    fn recv_event(&self) -> echo_media::EventRecv {
        let event = self.0.lock().ok().and_then(|mut events| events.pop_front());
        Box::pin(std::future::ready(event))
    }
}

/// A data channel the test feeds while the call runs; it ends with its sender.
struct Fed(Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>>);

impl echo_media::EventChannel for Fed {
    fn max_message(&self) -> usize {
        echo_media::DEFAULT_MAX_MESSAGE
    }
    fn send_event(&self, _: String) -> echo_media::EventFuture {
        Box::pin(std::future::ready(Ok(true)))
    }
    fn recv_event(&self) -> echo_media::EventRecv {
        let events = self.0.clone();
        Box::pin(async move { events.lock().await.recv().await })
    }
}

/// A live data channel and the sender of its server events.
#[must_use]
pub fn channel() -> (Arc<dyn echo_media::EventChannel>, mpsc::UnboundedSender<String>) {
    let (sender, events) = mpsc::unbounded_channel();
    (Arc::new(Fed(Arc::new(tokio::sync::Mutex::new(events)))), sender)
}

/// A [`Voice`] that renews into `spare`, and the sender of its frames.
#[must_use]
pub fn voice(spare: Option<Voice>) -> (Voice, mpsc::Sender<PcmFrame>) {
    let (frames, audio) = mpsc::channel(4);
    let states = watch::channel(PeerState::New).0;
    let spare = Mutex::new(spare.map(Box::new));
    (
        Voice {
            states,
            audio,
            spare,
            held_answer: None,
            events: None,
            video: None,
        },
        frames,
    )
}

impl MediaPeer for Voice {
    fn events(&self) -> Option<Arc<dyn echo_media::EventChannel>> {
        self.events.clone()
    }
    fn video(&self) -> Option<Arc<dyn echo_media::VideoChannel>> {
        self.video.clone()
    }
    fn create(_: PeerConfig) -> impl Future<Output = Result<Self, echo_media::Error>> {
        std::future::ready(Err(echo_media::Error::InvalidConfig))
    }
    fn offer(&self) -> impl Future<Output = Result<String, echo_media::Error>> {
        self.states.send_replace(PeerState::Connecting);
        std::future::ready(Ok("fixture-offer".into()))
    }
    fn apply_answer(&self, _: &str) -> impl Future<Output = Result<(), echo_media::Error>> {
        if let Some(applied) = &self.held_answer {
            applied.notify_one();
        } else {
            self.states.send_replace(PeerState::Connected);
        }
        std::future::ready(Ok(()))
    }
    fn states(&self) -> watch::Receiver<PeerState> {
        self.states.subscribe()
    }
    fn observe_setup(&self, _: SetupObserver) -> Result<(), echo_media::Error> {
        Ok(())
    }
    fn send(&self, _: PcmFrame) -> Result<(), echo_media::Error> {
        Ok(())
    }
    async fn recv(&mut self) -> Result<Option<PcmFrame>, echo_media::Error> {
        Ok(self.audio.recv().await)
    }
    fn reset_receive(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        while self.audio.try_recv().is_ok() {}
        std::future::ready(Ok(()))
    }
    fn dropped_frames(&self) -> DropCounts {
        DropCounts::default()
    }
    fn close(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        self.states.send_replace(PeerState::Closed);
        std::future::ready(Ok(()))
    }
    fn renew(&self, _: Option<SetupObserver>) -> Option<Renewal<Self>> {
        let spare = self.spare.lock().ok()?.take()?;
        spare.states.send_replace(PeerState::Connecting);
        Some(tokio::spawn(async move { Ok((*spare, "retry-offer".into())) }))
    }
}
