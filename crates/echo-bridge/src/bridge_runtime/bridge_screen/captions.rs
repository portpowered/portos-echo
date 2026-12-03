//! Captions of the agent's speech, mirroring `Lips`: the voice loop hands
//! each assistant transcript piece over with its audio anchor and never
//! waits; a caption task shows the text when its audio is handed to the Echo
//! and writes one structure-only `caption.reply` row per reply. Readings are
//! added there too, never on the voice path.
//!
//! Mute is ordered on the voice path: the voice loop stamps each piece and
//! each hand-off with what the screen showed, and the caption task reads the
//! face before it applies any input. Words said or handed while muted stay off
//! the screen however late the task sees them or the unmute.
use super::caption_strip::{Audio, CaptionSink, Piece, Readings, Reason, Strip};
use crate::bridge_mcp::bridge_presentation::Face;
use crate::bridge_trace::Trace;
use echo_config::{CaptionReadings, ScreenConfig};
use echo_screen_contract::caption::CaptionEvent;
use echo_sub_pacer::Position;
use std::future::Future;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

/// Pieces in flight to the caption task; a full queue drops and counts them.
const INPUT_CAPACITY: usize = 64;

impl CaptionSink for echo_screen_server::CaptionSender {
    fn send(&self, event: &CaptionEvent) -> impl Future<Output = echo_screen_server::CaptionSent> + Send {
        Self::send(self, event)
    }
}

enum Input {
    Piece(Piece),
    Settled,
}

/// What the pacer adapter reports to captions.
#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Handed,
    Reset(Reason),
    Settled,
}

/// The voice side's handle. Every call returns at once.
pub(crate) struct Captions {
    input: mpsc::Sender<Input>,
    audio: watch::Sender<Audio>,
    /// What the screen shows, read at each hand-off.
    face: watch::Receiver<Face>,
    dropped: Arc<AtomicU64>,
}

/// The handle and the task it feeds.
pub(crate) struct CaptionTask {
    captions: Captions,
    task: tokio::task::JoinHandle<()>,
}

tokio::task_local! {
    static CURRENT: Captions;
}

impl super::Screen {
    /// None with no screen or with captions off.
    pub(crate) fn captions(&self, config: Option<&ScreenConfig>, trace: &Trace) -> Option<CaptionTask> {
        let config = config.filter(|config| config.captions)?;
        let sink = self.server.as_ref()?.captions();
        let linger = Duration::from_millis(config.caption_linger_ms.into());
        let readings = readings(config.caption_readings);
        Some(spawn(sink, self.presentation.faces(), linger, readings, trace.clone()))
    }
}

/// `auto` adds Chinese, Japanese and Korean readings; `off` never does. Both
/// tag each line with the language of its script, so the page picks the
/// right glyph forms.
pub(crate) fn readings(readings: CaptionReadings) -> Readings {
    match readings {
        CaptionReadings::Auto => &echo_ruby::Builtin,
        CaptionReadings::Off => &echo_ruby::Bare,
    }
}

pub(crate) fn spawn(
    sink: impl CaptionSink,
    faces: watch::Receiver<Face>,
    linger: Duration,
    readings: Readings,
    trace: Trace,
) -> CaptionTask {
    let (input, inputs) = mpsc::channel(INPUT_CAPACITY);
    let (audio, audios) = watch::channel(Audio::default());
    let dropped = Arc::new(AtomicU64::new(0));
    let face = faces.clone();
    let feeds = Feeds {
        inputs,
        audios,
        faces,
        faces_open: true,
        dropped: dropped.clone(),
    };
    let task = tokio::spawn(run(Strip::new(sink, linger, readings), feeds, trace));
    CaptionTask {
        captions: Captions {
            input,
            audio,
            face,
            dropped,
        },
        task,
    }
}

/// Bind captions to the voice work. When the work ends, the task clears the
/// strip, writes its last row and stops.
pub(crate) async fn scope<F: Future>(task: Option<CaptionTask>, work: F) -> F::Output {
    let Some(CaptionTask { captions, task }) = task else {
        return work.await;
    };
    let output = CURRENT.scope(captions, work).await;
    let _ = task.await;
    output
}

/// An assistant transcript piece, anchored to the reply audio received so far
/// and stamped with what the screen shows as it arrives.
pub(crate) fn piece(position: Position, text: &str, done: bool) {
    let _ = CURRENT.try_with(|captions| {
        let piece = Piece {
            generation: position.generation,
            anchor: position.received,
            text: text.to_owned(),
            done,
            at: Instant::now(),
            face: *captions.face.borrow(),
        };
        if captions.input.try_send(Input::Piece(piece)).is_err() {
            captions.dropped.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// A hand-off, a reset of the reply queue, or a settled reply. A hand-off
/// carries whether the screen showed the face as it happened.
pub(crate) fn mark(position: Position, mark: Mark) {
    let _ = CURRENT.try_with(|captions| match mark {
        Mark::Handed => {
            let face = *captions.face.borrow();
            let at = Instant::now();
            captions.audio.send_modify(|audio| audio.handed(position, face, at));
        }
        Mark::Reset(reason) => captions.audio.send_modify(|audio| audio.reset(position, reason)),
        Mark::Settled => {
            // A lost boundary only folds this reply's counts into the next row.
            let _ = captions.input.try_send(Input::Settled);
        }
    });
}

struct Feeds {
    inputs: mpsc::Receiver<Input>,
    audios: watch::Receiver<Audio>,
    faces: watch::Receiver<Face>,
    faces_open: bool,
    dropped: Arc<AtomicU64>,
}

impl Feeds {
    /// Apply the face the screen shows now. Run before any piece or hand-off,
    /// so the strip's face is never older than a hand-off's stamp.
    async fn face<S: CaptionSink>(&mut self, strip: &mut Strip<S>) {
        if self.faces_open && self.faces.has_changed().unwrap_or(false) {
            let face = *self.faces.borrow_and_update();
            strip.face(face, Instant::now()).await;
        }
    }

    /// Apply the face that just changed. The run goes on when the screen
    /// stops reporting it.
    async fn faced<S: CaptionSink>(&mut self, strip: &mut Strip<S>, changed: bool) -> bool {
        if changed {
            let face = *self.faces.borrow_and_update();
            strip.face(face, Instant::now()).await;
        } else {
            self.faces_open = false;
        }
        true
    }

    /// Apply a piece or a settled reply; false once the voice side is gone.
    async fn input<S: CaptionSink>(&mut self, strip: &mut Strip<S>, input: Option<Input>) -> bool {
        self.face(strip).await;
        match input {
            Some(Input::Piece(piece)) => {
                strip.dropped(self.dropped.swap(0, Ordering::Relaxed));
                strip.piece(piece).await;
            }
            Some(Input::Settled) => strip.settled(Instant::now()).await,
            None => return false,
        }
        true
    }

    /// Apply the latest hand-off; false once the voice side is gone.
    async fn audio<S: CaptionSink>(&mut self, strip: &mut Strip<S>, changed: bool) -> bool {
        if changed {
            self.face(strip).await;
            let audio = *self.audios.borrow_and_update();
            strip.audio(audio, Instant::now()).await;
        }
        changed
    }
}

async fn run<S: CaptionSink>(mut strip: Strip<S>, mut feeds: Feeds, mut trace: Trace) {
    loop {
        let due = strip.linger_due();
        let open = tokio::select! {
            input = feeds.inputs.recv() => feeds.input(&mut strip, input).await,
            changed = feeds.audios.changed() => feeds.audio(&mut strip, changed.is_ok()).await,
            changed = feeds.faces.changed(), if feeds.faces_open => feeds.faced(&mut strip, changed.is_ok()).await,
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                strip.linger(Instant::now()).await;
                true
            }
        };
        if !open {
            break;
        }
        record(&mut trace, strip.take_rows());
    }
    strip.dropped(feeds.dropped.swap(0, Ordering::Relaxed));
    strip.end(Instant::now()).await;
    record(&mut trace, strip.take_rows());
}

fn record(trace: &mut Trace, rows: Vec<serde_json::Value>) {
    for row in rows {
        // Captions never fail the run; the trace reports its own failures.
        let _ = trace.record("caption.reply", None, row);
    }
}

#[cfg(test)]
#[path = "captions_tests.rs"]
mod tests;
