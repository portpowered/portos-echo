//! Run-local PCM tap. Subscriptions only poll completed capture frames.
use echo_media::PcmFrame;

#[derive(Default)]
pub(crate) struct MicTap {
    #[cfg(test)]
    pub(crate) publish_calls: usize,
}

impl MicTap {
    pub(crate) fn subscribe(&self) -> MicSub {
        MicSub
    }

    pub(crate) fn has_subscriber(&mut self) -> bool {
        false
    }

    pub(crate) fn publish(&mut self, _frame: &PcmFrame) {
        #[cfg(test)]
        {
            self.publish_calls += 1;
        }
    }
}

pub(crate) struct MicSub;

impl MicSub {
    pub(crate) fn try_recv(&mut self) -> Option<PcmFrame> {
        None
    }

    pub(crate) fn dropped(&self) -> u64 {
        0
    }
}
