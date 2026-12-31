//! Faces from her own words (owner, 2026-12-12). A GPT-Live (v3) voice has
//! no function tools, so it cannot call `show_emotion` without a hand-off
//! that costs seconds. Instead the bridge reads her output transcript as it
//! comes, finds a few cues in it (`cues.rs`) and shows the cue's face when
//! the cue's words are heard: on the captions' playout clock, at the
//! utterance's first audio frame plus the characters before the cue at the
//! captions' default speaking rate. A face stays [`FACE`] and the next comes
//! at least [`GAP`] after it; words cut by a barge-in never show one, and a
//! cut ends a face that shows. A face asked for with `show_emotion` wins: an
//! auto face never covers one. A face the pack cannot draw is skipped
//! (`no_art`). The trace holds only the face and the cue's category
//! (`emotion.auto`, `emotion.auto_skipped`), never her words. A realtime
//! (v2) voice shows faces itself, so it gets none of these.
use super::Faces;
use super::cues::{Cue, Scanner};
use crate::bridge_presentation::Auto;
use crate::bridge_screen::caption_strip::{Audio, FRAME_MS, Reset};
use crate::bridge_screen::captions::Mark;
use crate::bridge_screen::emotion;
use echo_config::LiveProtocol;
use echo_sub_pacer::Position;
use serde_json::json;
use std::collections::VecDeque;
use std::future::Future;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// How long an auto face shows.
pub const FACE: Duration = Duration::from_millis(2_000);
/// The least time from one auto face to the next.
pub const GAP: Duration = Duration::from_millis(2_000);
/// Milliseconds a character takes to say: the captions' default Latin rate.
const SPEAKING_MS: u64 = 67;
/// A cue heard more than this many frames ago (one second) is dropped.
const LATE_FRAMES: u64 = 50;
const INPUT_CAPACITY: usize = 64;
const QUEUE_MAX: usize = 32;

enum Input {
    Piece {
        generation: u64,
        anchor: u64,
        text: String,
        done: bool,
    },
    Settled,
}

/// The voice side's handle. Every call returns at once.
struct Feed {
    input: mpsc::Sender<Input>,
    audio: watch::Sender<Audio>,
}

/// The handle and the task it feeds.
pub struct TranscriptTask {
    feed: Feed,
    task: tokio::task::JoinHandle<()>,
}

tokio::task_local! {
    static CURRENT: Feed;
}

/// Faces from her words for a voice on `protocol`: a GPT-Live or Live API one,
/// which cannot show a face itself, only with `enabled` (`[screen] faces_from_transcript`) and a served screen.
#[must_use]
pub fn for_voice(faces: Option<Faces>, protocol: LiveProtocol, enabled: bool) -> Option<TranscriptTask> {
    let speaks_faces = match protocol {
        LiveProtocol::Live | LiveProtocol::LiveApi => true,
        LiveProtocol::Realtime => false,
    };
    let faces = faces.filter(|_| enabled && speaks_faces)?;
    Some(spawn(faces))
}

fn spawn(faces: Faces) -> TranscriptTask {
    let (input, inputs) = mpsc::channel(INPUT_CAPACITY);
    let (audio, audios) = watch::channel(Audio::default());
    let task = tokio::spawn(run(faces, inputs, audios));
    TranscriptTask {
        feed: Feed { input, audio },
        task,
    }
}

/// Bind the task to the voice work; it stops when the work ends.
pub async fn scope<F: Future>(task: Option<TranscriptTask>, work: F) -> F::Output {
    let Some(TranscriptTask { feed, task }) = task else {
        return work.await;
    };
    let output = CURRENT.scope(feed, work).await;
    let _ = task.await;
    output
}

/// An assistant transcript piece, anchored to the reply audio received so far.
pub fn piece(position: Position, text: &str, done: bool) {
    let _ = CURRENT.try_with(|feed| {
        let input = Input::Piece {
            generation: position.generation,
            anchor: position.received,
            text: text.to_owned(),
            done,
        };
        // A full queue loses a piece: at worst a face is not shown.
        let _ = feed.input.try_send(input);
    });
}

/// A hand-off, a reset of the reply queue, or a settled reply.
pub fn mark(position: Position, mark: Mark) {
    let _ = CURRENT.try_with(|feed| match mark {
        Mark::Handed => {
            let at = Instant::now();
            let face = crate::bridge_presentation::Face::Shown;
            feed.audio.send_modify(|audio| audio.handed(position, face, at));
        }
        Mark::Reset(reason) => feed.audio.send_modify(|audio| audio.reset(position, reason)),
        Mark::Settled => {
            let _ = feed.input.try_send(Input::Settled);
        }
    });
}

/// A cue waiting for its words to be heard.
struct Due {
    frame: u64,
    cue: Cue,
}

/// What the task knows: where the audio is, the utterance being read and the
/// cues waiting for their words.
#[derive(Default)]
struct Cues {
    audio: Audio,
    generation: u64,
    scanner: Scanner,
    /// The utterance's first piece came with this many reply frames received.
    onset: Option<u64>,
    /// The utterance has had text since its last `done`.
    spoken: bool,
    queue: VecDeque<Due>,
    shown: Option<Instant>,
}

impl Cues {
    fn piece(&mut self, generation: u64, anchor: u64, text: &str, done: bool) {
        if generation < self.audio.position.generation {
            return;
        }
        if generation != self.generation {
            self.forget();
            self.generation = generation;
        }
        let onset = *self.onset.get_or_insert(anchor);
        // A `done` repeats the utterance's text: it counts only when no delta came.
        let text = if done && self.spoken { "" } else { text };
        for (offset, cue) in self.scanner.push(text, done) {
            if self.queue.len() < QUEUE_MAX {
                let frame = onset + offset.saturating_mul(SPEAKING_MS) / FRAME_MS;
                self.queue.push_back(Due { frame, cue });
            }
        }
        self.spoken = !done && (self.spoken || !text.is_empty());
        if done {
            self.scanner = Scanner::default();
            self.onset = None;
        }
    }

    /// New audio; true when a barge-in cut the reply.
    fn audio(&mut self, audio: Audio) -> bool {
        let cut = audio.position.generation != self.audio.position.generation && audio.reset == Reset::Cut;
        self.audio = audio;
        // Pieces may come before the reset that opened their generation.
        if audio.position.generation > self.generation {
            self.forget();
            self.generation = audio.position.generation;
        }
        cut
    }

    /// The reply's audio is all received: a cue past it is never heard.
    fn settled(&mut self) {
        let handed = self.audio.position.handed;
        self.queue.retain(|due| due.frame <= handed);
    }

    fn forget(&mut self) {
        self.queue.clear();
        self.scanner = Scanner::default();
        self.onset = None;
        self.spoken = false;
    }

    /// When the next cue's words are heard; none until its audio is handed.
    fn due(&self) -> Option<Instant> {
        self.audio.heard_at(self.queue.front()?.frame)
    }

    /// The cues heard by `now`, each with whether it is too late to show.
    fn take(&mut self, now: Instant) -> Vec<(Cue, bool)> {
        let hearing = self.audio.hearing(now);
        let mut taken = Vec::new();
        while let Some(due) = self
            .queue
            .front()
            .filter(|due| due.frame <= hearing && self.audio.at.is_some())
        {
            taken.push((due.cue, hearing - due.frame > LATE_FRAMES));
            self.queue.pop_front();
        }
        taken
    }

    /// The last auto face went up less than [`GAP`] ago.
    fn resting(&self, now: Instant) -> bool {
        self.shown.is_some_and(|shown| now < shown + GAP)
    }
}

async fn run(faces: Faces, mut inputs: mpsc::Receiver<Input>, mut audios: watch::Receiver<Audio>) {
    let mut cues = Cues::default();
    loop {
        let due = cues.due();
        tokio::select! {
            input = inputs.recv() => match input {
                Some(Input::Piece { generation, anchor, text, done }) => cues.piece(generation, anchor, &text, done),
                Some(Input::Settled) => cues.settled(),
                None => break,
            },
            changed = audios.changed() => {
                if changed.is_err() {
                    break;
                }
                let audio = *audios.borrow_and_update();
                if cues.audio(audio) {
                    let _ = faces.presentation.clear_auto_emotion();
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {}
        }
        let now = Instant::now();
        for (cue, late) in cues.take(now) {
            if late {
                faces.auto_skipped(cue, "late");
            } else if cues.resting(now) {
                faces.auto_skipped(cue, "rate");
            } else if faces.auto(cue).await {
                cues.shown = Some(now);
            }
        }
    }
}

impl Faces {
    /// Show `cue`'s face from her words, unless the pack cannot draw it, a
    /// face that was asked for is up, or something covers the face; true when shown.
    async fn auto(&self, cue: Cue) -> bool {
        if !self.art.draws(cue.face).await {
            self.auto_skipped(cue, "no_art");
            return false;
        }
        let Some(state) = emotion::face(cue.face) else {
            return false;
        };
        let reason = match self.presentation.show_auto_emotion(state, Instant::now() + FACE) {
            Ok(Auto::Shown) => {
                self.record("emotion.auto", json!({ "name": cue.face, "cue": cue.category }));
                return true;
            }
            Ok(Auto::Held) => "explicit",
            Ok(Auto::Covered) => "screen_busy",
            Err(_) => return false,
        };
        self.auto_skipped(cue, reason);
        false
    }

    fn auto_skipped(&self, cue: Cue, reason: &str) {
        let fields = json!({ "name": cue.face, "cue": cue.category, "reason": reason });
        self.record("emotion.auto_skipped", fields);
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
