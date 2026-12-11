//! The reply's voice effect. The speaker gets the effected frame; the lip
//! analyser gets the dry frame whose sound that effected frame carries, from
//! as many frames back as the effect holds it, so the mouth shapes what is
//! heard when it is heard. Silent frames queued after the reply's last one
//! play out what the effect still holds.
use echo_audio::{VoiceEffect, VoiceOptions};
use echo_core_api::{PacerVoice, ReplyFrame};

/// Frames the effect holds back: its latency.
pub(crate) const HELD: usize = VoiceEffect::LATENCY_FRAMES;
const SAMPLES: usize = 480;

pub(crate) struct Voice {
    effect: VoiceEffect,
    /// The dry frames inside the effect, oldest at `next`, and whether each
    /// is reply audio rather than a frame of the silent tail.
    dry: [ReplyFrame; HELD],
    reply: [bool; HELD],
    next: usize,
    /// The dry frame whose sound the last effected frame carries.
    heard: ReplyFrame,
    /// Silent tail frames still queued, always the newest in the queue.
    tail: usize,
    samples: [i16; SAMPLES],
    effected: [i16; SAMPLES],
}

impl Voice {
    pub(crate) fn new(voice: PacerVoice) -> Self {
        Self {
            effect: VoiceEffect::new(VoiceOptions {
                semitones: voice.semitones,
                formant_percent: voice.formant_percent,
                presence_db: voice.presence_db,
            }),
            dry: [[0; 960]; HELD],
            reply: [false; HELD],
            next: 0,
            heard: [0; 960],
            tail: 0,
            samples: [0; SAMPLES],
            effected: [0; SAMPLES],
        }
    }

    /// A cut, a new reply or a closed run: nothing held plays any more.
    pub(crate) fn reset(&mut self) {
        self.effect.reset();
        self.dry = [[0; 960]; HELD];
        self.reply = [false; HELD];
        self.next = 0;
        self.heard = [0; 960];
        self.tail = 0;
    }

    /// The reply's input ended: queue the silence that plays out the effect.
    pub(crate) fn finish(&mut self) -> usize {
        self.tail = HELD;
        HELD
    }

    /// Queued frames that are newer than any reply frame pushed now.
    pub(crate) fn tail(&self) -> usize {
        self.tail
    }

    /// Effect the frame the clock took, in place. `queued` is the queue's
    /// depth before and after it was taken.
    pub(crate) fn apply(&mut self, frame: &mut ReplyFrame, queued: (usize, usize)) {
        let (before, after) = queued;
        // Only a frame taken from the queue ahead of the tail is reply audio;
        // a concealment fade is made by the clock.
        let reply = after < before && after >= self.tail;
        self.tail = self.tail.min(after);
        for (sample, bytes) in self.samples.iter_mut().zip(frame.as_chunks::<2>().0) {
            *sample = i16::from_le_bytes(*bytes);
        }
        self.effect.process(&self.samples, &mut self.effected);
        self.heard = self.dry[self.next];
        self.dry[self.next] = *frame;
        self.reply[self.next] = reply;
        self.next = (self.next + 1) % HELD;
        for (bytes, sample) in frame.as_chunks_mut::<2>().0.iter_mut().zip(&self.effected) {
            *bytes = sample.to_le_bytes();
        }
    }

    /// The dry frame the lip analyser gets for the last effected frame.
    pub(crate) fn heard(&self) -> &ReplyFrame {
        &self.heard
    }

    /// Reply frames received but not yet heard, given the queue's depth:
    /// those queued ahead of the tail and those the effect still holds.
    pub(crate) fn unheard(&self, queued: usize) -> usize {
        queued.saturating_sub(self.tail) + self.reply.iter().filter(|reply| **reply).count()
    }
}
