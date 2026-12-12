//! PCM boundaries for the run owner; media owns Opus and the 48 kHz track.
use crate::{
    Error,
    bridge_world::{Controller, PacerPort},
};
use echo_audio::PcmResampler;
use echo_core_api::{Command, PacerCommand, PacerEvent, ReplyFrame};
use echo_link::PcmFormat;
use echo_media::PcmFrame;
use echo_sub_pacer::{Heard, LipStats, Playout, State};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

const CAPTURE_BYTES: usize = 8192;
// A maximum-size mono chunk, one buffered 20 ms block (at most 960 input
// samples), the 128-tap filter and a partial output frame. Capture never upsamples.
const CAPTURE_FRAMES: usize = (CAPTURE_BYTES / 2 + 960 + 128 + 319).div_ceil(320);

struct Converter {
    resampler: PcmResampler,
    scratch: Vec<i16>,
}

impl Converter {
    fn new(format: PcmFormat, target: u32) -> Result<Self, Error> {
        let format = echo_contracts::wyoming::AudioFormat {
            rate: format.rate,
            width: format.width,
            channels: format.channels,
            extra: std::collections::BTreeMap::default(),
        };
        let resampler = PcmResampler::new(&format, target)?;
        Ok(Self {
            scratch: vec![0; resampler.output_capacity()],
            resampler,
        })
    }

    fn process(&mut self, samples: &[i16], mut emit: impl FnMut(&[i16])) -> Result<(), Error> {
        let mut offset = 0;
        while offset < samples.len() {
            let progress = self.resampler.process(&samples[offset..], &mut self.scratch)?;
            offset += progress.consumed;
            emit(&self.scratch[..progress.written]);
        }
        Ok(())
    }

    fn finish(&mut self, mut emit: impl FnMut(&[i16])) -> Result<(), Error> {
        loop {
            let count = self.resampler.finish(&mut self.scratch)?;
            if count == 0 {
                return Ok(());
            }
            emit(&self.scratch[..count]);
        }
    }
}

/// Accept bounded Wyoming chunks and emit only complete mono/16 kHz frames.
/// Drop this owner on mute/cut to discard both filter history and partial input.
pub struct CaptureAudio {
    format: PcmFormat,
    converter: Converter,
    pending: Vec<i16>,
    samples: Box<[i16]>,
    frames: Vec<PcmFrame>,
    finished: bool,
}

impl CaptureAudio {
    /// # Errors
    /// Unsupported PCM formats fail before any samples are accepted.
    pub fn new(format: PcmFormat) -> Result<Self, Error> {
        Ok(Self {
            format,
            converter: Converter::new(format, 16_000)?,
            pending: Vec::with_capacity(320),
            samples: vec![0; CAPTURE_BYTES / 2].into_boxed_slice(),
            frames: Vec::with_capacity(CAPTURE_FRAMES),
            finished: false,
        })
    }

    /// # Errors
    /// Reject format changes, oversized/noninterleaved chunks and post-finish input.
    pub fn process(&mut self, format: &PcmFormat, bytes: &[u8]) -> Result<&[PcmFrame], Error> {
        let stride = 2 * usize::from(self.format.channels);
        if self.finished || format != &self.format || bytes.len() > CAPTURE_BYTES || !bytes.len().is_multiple_of(stride)
        {
            return Err(Error::Audio);
        }
        let samples = &mut self.samples[..bytes.len() / 2];
        for (sample, &bytes) in samples.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(bytes);
        }
        self.frames.clear();
        let (pending, frames) = (&mut self.pending, &mut self.frames);
        self.converter
            .process(samples, |samples| frame_capture(pending, samples, frames))?;
        Ok(frames)
    }

    /// Drain filter delay, keeping an incomplete 20 ms tail unpadded and unsent.
    /// # Errors
    /// Returns a fixed conversion error. Repeated finish emits no additional frames.
    pub fn finish(&mut self) -> Result<&[PcmFrame], Error> {
        self.frames.clear();
        self.finished = true;
        let (pending, frames) = (&mut self.pending, &mut self.frames);
        self.converter
            .finish(|samples| frame_capture(pending, samples, frames))?;
        Ok(frames)
    }

    /// Number of unsent mono/16 kHz samples, after finish for final tail accounting.
    #[must_use]
    pub fn tail_samples(&self) -> usize {
        self.pending.len()
    }
}

fn frame_capture(pending: &mut Vec<i16>, samples: &[i16], frames: &mut Vec<PcmFrame>) {
    for &sample in samples {
        pending.push(sample);
        if pending.len() == 320 {
            let mut frame = [0; 320];
            frame.copy_from_slice(pending);
            frames.push(frame);
            pending.clear();
        }
    }
}

/// Resampling and the synchronous service port to the World-owned reply.
pub struct ReplyAudio {
    converter: Converter,
    port: PacerPort,
    scratch: Option<Box<ReplyFrame>>,
    partial: usize,
    microphone: PacerEvent,
}

pub struct ReplySettlement {
    pub playout: Playout,
    pub heard: Heard,
    pub lip_stats: LipStats,
}

fn reply_converter() -> Result<Converter, Error> {
    Converter::new(crate::bridge_audio::format(16_000), 24_000)
}

impl ReplyAudio {
    /// `standalone` is the World the reply paces on outside a voice scope (`PacerPort::open`): a fresh one
    /// (`Controller::new`) in the bridge; component fixtures pass the voice fixture's floor.
    ///
    /// # Errors
    /// Reports PCM converter initialization failure.
    pub fn new(lead_ms: u16, standalone: fn() -> Arc<Controller>) -> Result<Self, Error> {
        let adaptive = crate::clock_receipt::Context::current().is_none();
        Self::with_pacing(lead_ms, adaptive, standalone)
    }

    fn with_pacing(lead_ms: u16, adaptive: bool, standalone: fn() -> Arc<Controller>) -> Result<Self, Error> {
        Ok(Self {
            converter: reply_converter()?,
            port: PacerPort::open(lead_ms, adaptive, standalone),
            scratch: Some(Box::new([0; 960])),
            partial: 0,
            microphone: PacerEvent::MicrophoneFrame(Box::new([0; 320])),
        })
    }

    /// # Errors
    /// Rejects post-finish input and converter failures without decoding Opus again.
    pub fn push(&mut self, frame: &PcmFrame) -> Result<(), Error> {
        if self.finished() {
            return Err(Error::Audio);
        }
        let (port, scratch, partial) = (&self.port, &mut self.scratch, &mut self.partial);
        self.converter
            .process(frame, |samples| frame_reply(port, scratch, partial, samples))
    }

    /// Flush accepted PCM exactly once. Every input frame yields 480 output samples.
    /// # Errors
    /// Reports converter failure or an incomplete output frame; never pads a tail.
    pub fn finish(&mut self) -> Result<(), Error> {
        let (port, scratch, partial) = (&self.port, &mut self.scratch, &mut self.partial);
        port.send(PacerEvent::InputFinished);
        self.converter
            .finish(|samples| frame_reply(port, scratch, partial, samples))?;
        if *partial != 0 {
            return Err(Error::Audio);
        }
        Ok(())
    }

    /// # Errors
    /// Reports PCM converter initialization failure.
    pub fn reset(&mut self, cut: bool) -> Result<Playout, Error> {
        let playout = self.port.read(State::playout);
        self.port
            .send(if cut { PacerEvent::Cut } else { PacerEvent::ReplyOpened });
        self.partial = 0;
        self.converter = reply_converter()?;
        Ok(playout)
    }

    pub fn discard_output(&mut self) {
        self.partial = 0;
        self.port.send(PacerEvent::RemoteEnd);
    }

    #[must_use]
    pub fn arrived(&self, audible: bool) -> Duration {
        self.port.send(PacerEvent::PeerFrameArrived { audible });
        self.port.read(State::target)
    }

    pub fn discarded(&self) {
        self.port.send(PacerEvent::PeerFrameDiscarded);
    }

    pub fn microphone(&mut self, frame: &PcmFrame) {
        if let PacerEvent::MicrophoneFrame(scratch) = &mut self.microphone {
            **scratch = *frame;
            self.port.dispatch(&mut self.microphone);
        }
    }

    /// Cancellation while waiting consumes no PCM. The single staged frame
    /// remains in World until the transport takes it or the reply is cut.
    pub async fn stage(&mut self, allow_fade: bool) -> Option<ReplyFrame> {
        let mut out = self.port.send(PacerEvent::Offer { allow_fade });
        loop {
            if matches!(out.notification(), Some(Command::Pacer(PacerCommand::WriteFrame))) {
                return out.take_frame();
            }
            let deadline = self.port.playout_due()?;
            tokio::time::sleep_until(deadline).await;
            out = self.port.send(PacerEvent::Tick);
        }
    }

    pub fn handed(&self) {
        // The pacer still owns the clean staged reply. Only the speaker's
        // transport copy is mixed, so lips and captions use the reply alone.
        self.port.handed();
    }

    /// Hand an assistant transcript piece to captions; never waits.
    pub fn caption(&self, text: &str, done: bool) {
        self.port.caption(text, done);
    }

    #[must_use]
    pub fn played(&self) -> bool {
        matches!(
            self.port.send(PacerEvent::Played).notification(),
            Some(Command::Pacer(PacerCommand::PlayoutFinished))
        )
    }

    #[must_use]
    pub fn settle(&self) -> ReplySettlement {
        let (playout, heard) = self.port.read(|state| (state.playout(), state.heard()));
        self.port.send(PacerEvent::ReplySettled);
        ReplySettlement {
            playout,
            heard,
            lip_stats: self.port.take_lip_stats(),
        }
    }

    pub fn mouth_settle(&self) {
        self.port.send(PacerEvent::MouthSettled);
    }

    #[must_use]
    pub fn mouth_due(&self) -> Option<Instant> {
        self.port.instant(self.port.read(State::mouth_due))
    }

    #[must_use]
    pub fn mouth_change(&self) -> Option<bool> {
        self.port.mouth_change()
    }

    #[must_use]
    pub fn sounded(&self) -> bool {
        self.port.read(State::sounded)
    }

    #[must_use]
    pub fn voiced(&self) -> bool {
        self.port.read(State::view).playing
    }

    #[must_use]
    pub fn has_frames(&self) -> bool {
        self.port.read(State::view).depth != 0
    }

    #[must_use]
    pub fn stalled(&self) -> bool {
        self.port.read(State::stalled)
    }

    #[must_use]
    pub fn spoken(&self) -> bool {
        self.port.read(State::spoken)
    }

    #[must_use]
    pub fn finished(&self) -> bool {
        self.port.read(State::finished)
    }

    /// Transferred all retained frames. The device still owes a Played receipt.
    #[must_use]
    pub fn drained(&self) -> bool {
        self.partial == 0 && self.port.read(State::drained)
    }

    #[must_use]
    pub fn dropped_frames(&self) -> u64 {
        self.port.read(State::dropped)
    }

    /// Receive and acknowledge one queued frame at the standalone PCM boundary.
    pub async fn next_frame(&mut self) -> Option<Vec<u8>> {
        let frame = self.stage(false).await?;
        self.handed();
        Some(frame.to_vec())
    }

    /// A reply on the voice fixture's World that leads by `u16::MAX` ms, without adapting.
    /// # Errors
    /// Reports PCM converter initialization failure.
    #[cfg(any(test, feature = "fake"))]
    pub fn try_mouth_fixture() -> Result<Self, Error> {
        Self::with_pacing(u16::MAX, false, Controller::for_voice_fixture)
    }

    /// Queue one reply frame as converted PCM.
    /// # Errors
    /// The frame scratch is taken.
    #[cfg(any(test, feature = "fake"))]
    pub fn try_push_pcm(&mut self, frame: &ReplyFrame) -> Result<(), Error> {
        **self.scratch.as_mut().ok_or(Error::Audio)? = *frame;
        push_frame(&self.port, &mut self.scratch);
        Ok(())
    }

    /// Queue `frame` and hand it to the transport at once; an empty frame does nothing.
    /// # Errors
    /// `frame` is not one reply frame, or the pacer staged none.
    #[cfg(any(test, feature = "fake"))]
    pub fn try_handoff(&mut self, frame: &[u8]) -> Result<(), Error> {
        if frame.is_empty() {
            return Ok(());
        }
        self.try_push_pcm(frame.try_into().map_err(|_| Error::Audio)?)?;
        self.port
            .send(PacerEvent::Offer { allow_fade: false })
            .take_frame()
            .ok_or(Error::Audio)?;
        self.handed();
        Ok(())
    }
}

fn frame_reply(port: &PacerPort, scratch: &mut Option<Box<ReplyFrame>>, partial: &mut usize, samples: &[i16]) {
    for sample in samples {
        let Some(buffer) = scratch.as_mut() else { return };
        buffer[*partial..*partial + 2].copy_from_slice(&sample.to_le_bytes());
        *partial += 2;
        if *partial == buffer.len() {
            push_frame(port, scratch);
            *partial = 0;
        }
    }
}

fn push_frame(port: &PacerPort, scratch: &mut Option<Box<ReplyFrame>>) {
    // Temporarily move the buffer into the synchronous event and recover it.
    let Some(frame) = scratch.take() else { return };
    let mut event = PacerEvent::PcmPushed(frame);
    port.dispatch(&mut event);
    if let PacerEvent::PcmPushed(frame) = event {
        *scratch = Some(frame);
    }
}

/// A frame the peer received, as the call's audio event.
pub(super) fn received(
    state: &crate::bridge_world::CallPort,
    generation: u64,
    frame: &Result<Option<PcmFrame>, echo_media::Error>,
) -> Result<super::MediaEvent, Error> {
    match frame {
        Ok(Some(frame)) => remote_audio(state, generation, frame).map(super::MediaEvent::audio),
        Ok(None) => Err(Error::Unavailable),
        Err(error) => Err(media_error(*error)),
    }
}

/// Deliver a received frame only within the current receive generation.
pub(super) fn remote_audio(
    state: &crate::bridge_world::CallPort,
    generation: u64,
    frame: &PcmFrame,
) -> Result<PcmFrame, Error> {
    let (action, frame) = state
        .send(|call| echo_core_api::CallEvent::RemoteAudioFrame {
            call,
            generation,
            frame,
        })
        .into_parts();
    if matches!(action, Some(echo_core_api::CallCommand::DeliverRemoteAudio { .. })) {
        return frame.ok_or(Error::Unavailable);
    }
    Err(Error::Unavailable)
}

pub(super) fn media_error(error: echo_media::Error) -> Error {
    match error {
        echo_media::Error::Deadline => Error::Deadline,
        echo_media::Error::Audio => Error::Audio,
        echo_media::Error::InvalidSdp => Error::Decode,
        _ => Error::Unavailable,
    }
}

#[cfg(test)]
#[path = "call_audio_tests.rs"]
mod tests;
