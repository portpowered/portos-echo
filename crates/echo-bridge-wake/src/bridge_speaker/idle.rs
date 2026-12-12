//! Play a clip bed while there is no foreground speaker stream.
use super::{Speaker, channel, cut};
use crate::Error;
use echo_link::{EchoLink, PlayOutcome};
use std::{future::Future, sync::atomic::Ordering, time::Duration};
use tokio::{
    sync::watch,
    time::{Instant, timeout},
};

pub const FRAME: Duration = Duration::from_millis(20);
const SETTLE: Duration = Duration::from_secs(2);

impl Speaker {
    /// # Errors
    /// `work` failed, or the speaker's idle supervision failed.
    pub async fn idle_scope<T>(
        client: &impl EchoLink,
        work: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        let speaker = Self::current();
        let (done, stop) = watch::channel(false);
        let work = async {
            let result = work.await;
            done.send_replace(true);
            result
        };
        let supervisor = async {
            let result = speaker.supervise(client, stop).await;
            if result.is_err() {
                speaker.stop_all_clips();
            }
            result
        };
        tokio::pin!(supervisor);
        tokio::select! {
            result = work => {
                let cleanup = supervisor.await;
                result.and_then(|value| cleanup.map(|()| value))
            }
            result = &mut supervisor => {
                result?;
                Err(Error::Control)
            }
        }
    }

    async fn supervise(&self, client: &impl EchoLink, mut stop: watch::Receiver<bool>) -> Result<(), Error> {
        while !*stop.borrow() {
            tokio::select! {
                biased;
                _ = stop.changed() => break,
                () = self.until(|| self.has_bed() && self.available()) => {}
            }
            let owner = self.owner.lock().await;
            if self.available() && self.has_bed() {
                self.play_bed(client, &mut stop).await?;
            }
            drop(owner);
        }
        Ok(())
    }

    async fn play_bed<L: EchoLink>(&self, client: &L, stop: &mut watch::Receiver<bool>) -> Result<(), Error> {
        let (sink, source) = channel(client);
        self.idle_receipts.fetch_add(1, Ordering::Relaxed);
        // Looping clips keep this stream until a stop or foreground handoff.
        // Frame delivery and the final receipt have their own deadlines.
        let playback = client.play_with_timeout(crate::bridge_audio::format(24_000), source, Duration::MAX);
        tokio::pin!(playback);
        let result = tokio::select! {
            biased;
            result = &mut playback => result.map_err(Error::from),
            result = self.produce_bed(&sink, stop) => async {
                let interrupted = result?;
                if interrupted {
                    // Keep the source open through the cut so the transport
                    // cannot race an ordinary audio-stop against the flush.
                    let stats = timeout(SETTLE, cut(client)).await.map_err(|_| Error::Deadline)??;
                    if let Some(clock) = crate::clock_receipt::Context::current() {
                        clock.discarded("clip", stats.dropped_frames)?;
                    }
                }
                drop(sink);
                let outcome = timeout(SETTLE, playback).await.map_err(|_| Error::Deadline)??;
                Ok(outcome)
            }.await,
        };
        match result {
            Ok(PlayOutcome::Played | PlayOutcome::Cut) => Ok(()),
            Err(error) => {
                self.idle_receipts.store(0, Ordering::Relaxed);
                Err(error)
            }
        }
    }

    async fn produce_bed(
        &self,
        sink: &impl echo_link::ReplySink,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<bool, Error> {
        let mut due = Instant::now();
        while self.has_bed() {
            if *stop.borrow() || !self.available() {
                return Ok(true);
            }
            tokio::select! {
                biased;
                _ = stop.changed() => return Ok(true),
                () = self.until(|| !self.available() || !self.has_bed()) => return Ok(!self.available()),
                result = timeout(SETTLE, self.bed_at(sink, due)) => {
                    result.map_err(|_| Error::Deadline)??;
                    super::submitted("clip")?;
                }
            }
            due = Instant::now() + FRAME;
        }
        Ok(false)
    }

    fn available(&self) -> bool {
        self.foreground.load(Ordering::Relaxed) == 0
    }

    async fn until(&self, condition: impl Fn() -> bool) {
        loop {
            let change = self.changed.notified();
            tokio::pin!(change);
            change.as_mut().enable();
            if condition() {
                return;
            }
            change.await;
        }
    }

    pub(super) async fn ready_bed(&self) {
        self.until(|| self.has_bed()).await;
    }

    #[must_use]
    pub fn idle_played() -> bool {
        super::CURRENT
            .try_with(|speaker| {
                speaker
                    .idle_receipts
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| count.checked_sub(1))
                    .is_ok()
            })
            .unwrap_or(false)
    }
}
