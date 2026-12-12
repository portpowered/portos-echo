//! The old names of `ReplyAudio`'s fixtures for echo-bridge's tests; a fixture error fails the test.
use crate::bridge_codex::ReplyAudio;
use echo_core_api::ReplyFrame;

pub(crate) trait ReplyFixture: Sized {
    fn mouth_fixture() -> Self;
    fn push_pcm(&mut self, frame: &ReplyFrame);
    fn test_handoff(&mut self, frame: &[u8]);
}

impl ReplyFixture for ReplyAudio {
    fn mouth_fixture() -> Self {
        Self::try_mouth_fixture().unwrap()
    }

    fn push_pcm(&mut self, frame: &ReplyFrame) {
        self.try_push_pcm(frame).unwrap();
    }

    fn test_handoff(&mut self, frame: &[u8]) {
        self.try_handoff(frame).unwrap();
    }
}
