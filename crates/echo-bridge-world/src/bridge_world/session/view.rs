//! What a run's session state says now; none of these change it.
use super::SessionPort;

impl SessionPort {
    #[must_use]
    pub fn closing(&self) -> bool {
        self.view().closing
    }

    #[cfg(any(test, feature = "fake"))]
    #[must_use]
    pub fn speaking(&self) -> bool {
        self.view().speaking
    }

    #[must_use]
    pub fn microphone_finished(&self) -> bool {
        self.view().microphone_finished
    }

    #[must_use]
    pub fn accepts_audio(&self) -> bool {
        self.view().accepts_reply_audio
    }

    pub fn cutting(&self) -> bool {
        self.read(echo_sub_session::State::cutting)
    }

    #[cfg(any(test, feature = "fake"))]
    pub fn retired(&self) -> bool {
        self.read(echo_sub_session::State::retired)
    }

    pub fn has_played(&self) -> bool {
        self.read(echo_sub_session::State::has_played)
    }

    pub fn pending_cut_receipts(&self) -> usize {
        self.read(echo_sub_session::State::pending_cut_receipts)
    }

    #[must_use]
    pub fn complete(&self, stopped: bool, mouth_drained: bool) -> bool {
        self.read(|state| state.complete(stopped, mouth_drained))
    }

    #[must_use]
    pub fn ready_to_close(&self, stopped: bool, mouth_drained: bool) -> bool {
        self.read(|state| state.ready_to_close(stopped, mouth_drained))
    }
}
