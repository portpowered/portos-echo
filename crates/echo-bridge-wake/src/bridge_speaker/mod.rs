//! Bridge-owned playback and PCM mixing for one connected device.
pub mod alarm;
mod clip;
mod idle;
mod intake;
mod mixer;
pub use idle::FRAME as FRAME_DURATION;
pub mod tools;

use crate::Error;
use crate::bridge_trace::Trace;
use clip::ClipError;
use echo_core_api::ReplyFrame;
use echo_link::{CutStats, EchoLink, PlayOutcome, ReplySink};
use mixer::{ClipId, Frame, Mixer, SAMPLES, Source};
use std::{
    future::Future,
    num::NonZeroUsize,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicUsize, Ordering},
    },
};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tls_tests;

#[derive(Default)]
pub struct Speaker {
    owner: tokio::sync::Mutex<()>,
    mixer: Mutex<Mixer>,
    changed: tokio::sync::Notify,
    foreground: AtomicUsize,
    idle_receipts: AtomicUsize,
    loading: Admission,
}

struct Admission(Arc<tokio::sync::Semaphore>);

impl Default for Admission {
    fn default() -> Self {
        Self(Arc::new(tokio::sync::Semaphore::new(2)))
    }
}

struct Lifecycle {
    trace: Trace,
    run: Option<String>,
}

impl Lifecycle {
    fn started(mut trace: Trace, id: ClipId) -> Result<Self, ClipError> {
        let run = trace.current_run().map_err(|_| ClipError::Unavailable)?;
        trace
            .record(
                "clip.started",
                run.as_deref(),
                serde_json::json!({"clip_id":clip_id(id)}),
            )
            .map_err(|_| ClipError::Unavailable)?;
        Ok(Self { trace, run })
    }

    fn end(&self, id: ClipId, by: &'static str) {
        let _ = self.trace.clone().record(
            "clip.ended",
            self.run.as_deref(),
            serde_json::json!({"clip_id":clip_id(id),"by":by}),
        );
    }
}

fn clip_id(id: ClipId) -> String {
    format!("clip-{id}")
}

tokio::task_local! { static CURRENT: Arc<Speaker>; }

impl Speaker {
    pub fn scope<T>(work: impl Future<Output = T>) -> impl Future<Output = T> {
        CURRENT.scope(Self::current(), work)
    }

    pub fn current() -> Arc<Self> {
        CURRENT.try_with(Arc::clone).unwrap_or_default()
    }

    pub async fn claim<'a, L: EchoLink>(&'a self, client: &'a L) -> Output<'a, L> {
        self.foreground.fetch_add(1, Ordering::Relaxed);
        let demand = Foreground(self);
        self.changed.notify_waiters();
        Output {
            _owner: self.owner.lock().await,
            _demand: demand,
            client,
        }
    }

    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mix a one-shot clip of `pcm` at `gain`, as a decoded media file plays.
    #[cfg(any(test, feature = "fake"))]
    pub fn clip_fixture(&self, pcm: &[i16], gain: f32) {
        self.mixer().add(Source::Clip(mixer::Decoded {
            pcm: pcm.into(),
            looping: false,
            gain,
        }));
    }

    pub fn earcon(&self, pcm: Arc<[i16]>) -> Earcon<'_> {
        Earcon {
            speaker: self,
            id: self.mixer().add(Source::Earcon(pcm)),
        }
    }

    /// # Errors
    /// The sink refused the frame.
    pub async fn write_reply(&self, sink: &impl ReplySink, clean: &ReplyFrame) -> Result<bool, Error> {
        let (wire, ducked, through) = self.reply_bytes(clean);
        sink.send(wire).await?;
        self.mixer().advance(true, through);
        Ok(ducked)
    }

    fn reply_bytes(&self, clean: &ReplyFrame) -> (Vec<u8>, bool, ClipId) {
        let mut mixer = self.mixer();
        if !mixer.has_tracks() {
            return (clean.to_vec(), false, 0);
        }
        let mut reply = [0; SAMPLES];
        for (sample, &bytes) in reply.iter_mut().zip(clean.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(bytes);
        }
        let wire = wire_bytes(&mixer.render(Some(&reply)));
        (wire, mixer.has_clip(), mixer.cursor_fence())
    }

    async fn write_bed(&self, sink: &impl ReplySink) -> Result<(), echo_link::Error> {
        let (wire, through) = {
            let mut mixer = self.mixer();
            (wire_bytes(&mixer.render(None)), mixer.cursor_fence())
        };
        sink.send(wire).await?;
        self.mixer().advance(false, through);
        Ok(())
    }

    fn admit(&self, clip: mixer::Decoded, trace: Option<Trace>) -> Result<ClipId, ClipError> {
        let mut mixer = self.mixer();
        if mixer.clip_count() == mixer::MAX_CLIPS {
            return Err(ClipError::Busy);
        }
        let id = mixer.add(Source::Clip(clip));
        if let Some(trace) = trace {
            match Lifecycle::started(trace, id) {
                Ok(lifecycle) => mixer.observe(id, lifecycle),
                Err(error) => {
                    mixer.stop(Some(id));
                    return Err(error);
                }
            }
        }
        self.changed.notify_waiters();
        Ok(id)
    }

    pub fn stop_all_clips(&self) {
        self.stop_clip(None);
    }

    fn stop_clip(&self, id: Option<ClipId>) {
        self.mixer().stop_clip(id);
        self.changed.notify_waiters();
    }

    fn has_bed(&self) -> bool {
        self.mixer().clip_count() != 0
    }

    async fn bed_at(&self, sink: &impl ReplySink, when: tokio::time::Instant) -> Result<(), Error> {
        tokio::time::sleep_until(when).await;
        self.write_bed(sink).await.map_err(Error::from)
    }
}

struct Foreground<'a>(&'a Speaker);

impl Drop for Foreground<'_> {
    fn drop(&mut self) {
        self.0.foreground.fetch_sub(1, Ordering::Relaxed);
        self.0.changed.notify_waiters();
    }
}

fn wire_bytes(frame: &Frame) -> Vec<u8> {
    frame.iter().copied().flat_map(i16::to_le_bytes).collect()
}

pub fn channel<L: EchoLink>(client: &L) -> (L::ReplySink, L::ReplySource) {
    client.reply_channel(NonZeroUsize::MIN)
}

/// # Errors
/// The device link failed.
pub async fn cut(client: &impl EchoLink) -> Result<CutStats, echo_link::Error> {
    client.cut_with_stats().await
}

/// # Errors
/// There is no reply sink, the bed cannot be written, or the clock receipt failed.
pub async fn reply_bed(
    speaker: &Speaker,
    sink: Option<&impl ReplySink>,
    due: tokio::time::Instant,
) -> Result<(), Error> {
    let sink = sink.ok_or(Error::Wyoming)?;
    speaker.ready_bed().await;
    speaker.bed_at(sink, due).await?;
    submitted("clip")
}

/// # Errors
/// The clock receipt for `source` failed.
pub fn submitted(source: &'static str) -> Result<(), Error> {
    if let Some(clock) = crate::clock_receipt::Context::current() {
        clock.submitted(source)?;
    }
    Ok(())
}

/// Held through the device outcome and any additional source receipt fence.
pub struct Output<'a, L> {
    _owner: tokio::sync::MutexGuard<'a, ()>,
    _demand: Foreground<'a>,
    client: &'a L,
}

impl<L: EchoLink> Output<'_, L> {
    /// # Errors
    /// The device link failed or the playback timed out.
    pub async fn play(
        &self,
        source: L::ReplySource,
        budget: impl Into<echo_link::PlaybackTimeout> + Send,
    ) -> Result<PlayOutcome, echo_link::Error> {
        self.client
            .play_with_timeout(crate::bridge_audio::format(24_000), source, budget)
            .await
    }
}

pub struct Earcon<'a> {
    speaker: &'a Speaker,
    id: ClipId,
}

impl Earcon<'_> {
    /// # Errors
    /// The sink refused the earcon.
    pub async fn write(&self, sink: &impl ReplySink) -> Result<(), echo_link::Error> {
        self.speaker.write_bed(sink).await
    }
}

impl Drop for Earcon<'_> {
    fn drop(&mut self) {
        self.speaker.mixer().stop(Some(self.id));
    }
}
