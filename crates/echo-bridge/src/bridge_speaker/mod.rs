//! Bridge-owned playback and PCM mixing for one connected device.
mod mixer;
mod alarm;
mod clip;

use crate::Error;
use echo_core_api::ReplyFrame;
use echo_link::{CutStats, EchoLink, PlayOutcome, ReplySink};
use mixer::{ClipId, Frame, Mixer, SAMPLES, Source};
use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct Speaker {
    owner: tokio::sync::Mutex<()>,
    mixer: Mutex<Mixer>,
}

tokio::task_local! { static CURRENT: Arc<Speaker>; }

impl Speaker {
    pub(crate) fn scope<T>(work: impl Future<Output = T>) -> impl Future<Output = T> {
        CURRENT.scope(Self::current(), work)
    }

    pub(crate) fn current() -> Arc<Self> {
        CURRENT.try_with(Arc::clone).unwrap_or_default()
    }

    pub(crate) async fn claim<'a, L: EchoLink>(&'a self, client: &'a L) -> Output<'a, L> {
        Output {
            _owner: self.owner.lock().await,
            client,
        }
    }

    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn earcon(&self, pcm: Arc<[i16]>) -> Earcon<'_> {
        Earcon {
            speaker: self,
            id: self.mixer().add(Source::Earcon(pcm)),
        }
    }

    pub(crate) async fn write_reply(&self, sink: &impl ReplySink, clean: &ReplyFrame) -> Result<bool, Error> {
        let (wire, ducked) = self.reply_bytes(clean);
        sink.send(wire).await?;
        self.mixer().advance(true);
        Ok(ducked)
    }

    fn reply_bytes(&self, clean: &ReplyFrame) -> (Vec<u8>, bool) {
        let mut mixer = self.mixer();
        if !mixer.has_tracks() {
            return (clean.to_vec(), false);
        }
        let mut reply = [0; SAMPLES];
        for (sample, &bytes) in reply.iter_mut().zip(clean.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(bytes);
        }
        let wire = wire_bytes(mixer.render(Some(&reply)));
        (wire, mixer.has_clip())
    }

    async fn write_bed(&self, sink: &impl ReplySink) -> Result<(), echo_link::Error> {
        let wire = wire_bytes(self.mixer().render(None));
        sink.send(wire).await?;
        self.mixer().advance(false);
        Ok(())
    }
}

fn wire_bytes(frame: Frame) -> Vec<u8> {
    frame.into_iter().flat_map(i16::to_le_bytes).collect()
}

pub(crate) fn channel<L: EchoLink>(client: &L) -> (L::ReplySink, L::ReplySource) {
    client.reply_channel(NonZeroUsize::MIN)
}

pub(crate) async fn cut(client: &impl EchoLink) -> Result<CutStats, echo_link::Error> {
    client.cut_with_stats().await
}

/// Held through the device outcome and any additional source receipt fence.
pub(crate) struct Output<'a, L> {
    _owner: tokio::sync::MutexGuard<'a, ()>,
    client: &'a L,
}

impl<L: EchoLink> Output<'_, L> {
    pub(crate) async fn play(&self, source: L::ReplySource, budget: Duration) -> Result<PlayOutcome, echo_link::Error> {
        self.client
            .play_with_timeout(crate::bridge_audio::format(24_000), source, budget)
            .await
    }
}

pub(crate) struct Earcon<'a> {
    speaker: &'a Speaker,
    id: ClipId,
}

impl Earcon<'_> {
    pub(crate) async fn write(&self, sink: &impl ReplySink) -> Result<(), echo_link::Error> {
        self.speaker.write_bed(sink).await
    }
}

impl Drop for Earcon<'_> {
    fn drop(&mut self) {
        self.speaker.mixer().stop(Some(self.id));
    }
}
