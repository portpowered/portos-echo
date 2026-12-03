use echo_media::{DropCounts, MediaPeer, PcmFrame, PeerConfig, PeerState, SetupObserver, SetupStage};
use std::{
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::sync::watch;

pub(crate) struct Media {
    pub state: watch::Sender<PeerState>,
    pub closed: Arc<AtomicUsize>,
    pub setup: OnceLock<SetupObserver>,
    /// Notified to make the next media read fail, as a lost call does.
    pub lost: Arc<tokio::sync::Notify>,
}
impl MediaPeer for Media {
    fn create(_: PeerConfig) -> impl Future<Output = Result<Self, echo_media::Error>> {
        std::future::ready(Err(echo_media::Error::InvalidConfig))
    }
    fn offer(&self) -> impl Future<Output = Result<String, echo_media::Error>> {
        std::future::ready(Ok("fixture-offer".into()))
    }
    fn apply_answer(&self, answer: &str) -> impl Future<Output = Result<(), echo_media::Error>> {
        assert_eq!(answer, "fixture-answer");
        std::future::ready((|| {
            if let Some(observer) = self.setup.get() {
                observer(SetupStage::IceConnected)?;
                observer(SetupStage::DataChannelOpen)?;
            }
            self.state.send_replace(PeerState::Connected);
            Ok(())
        })())
    }
    fn states(&self) -> watch::Receiver<PeerState> {
        self.state.subscribe()
    }
    fn observe_setup(&self, observer: SetupObserver) -> Result<(), echo_media::Error> {
        self.setup.set(observer).map_err(|_| echo_media::Error::State)
    }
    fn send(&self, _: PcmFrame) -> Result<(), echo_media::Error> {
        Ok(())
    }
    async fn recv(&mut self) -> Result<Option<PcmFrame>, echo_media::Error> {
        self.lost.notified().await;
        Err(echo_media::Error::State)
    }
    fn dropped_frames(&self) -> DropCounts {
        DropCounts::default()
    }
    fn close(&mut self) -> impl Future<Output = Result<(), echo_media::Error>> {
        self.closed.fetch_add(1, Ordering::SeqCst);
        self.state.send_replace(PeerState::Closed);
        std::future::ready(Ok(()))
    }
}
