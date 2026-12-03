//! Captions of the agent's speech, mirroring `Lips`: the voice loop hands
//! each assistant transcript piece over with its audio anchor and never
//! waits; a caption task shows the text when its audio is handed to the Echo
//! and writes one structure-only `caption.reply` row per reply. Readings are
//! added there too, never on the voice path.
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
    fn wanted(&self) -> Option<bool> {
        Self::wanted(self)
    }

    fn send(&self, event: &CaptionEvent) -> usize {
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
        let sink = Box::new(self.server.as_ref()?.captions());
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
    sink: Box<dyn CaptionSink>,
    faces: watch::Receiver<Face>,
    linger: Duration,
    readings: Readings,
    trace: Trace,
) -> CaptionTask {
    let (input, inputs) = mpsc::channel(INPUT_CAPACITY);
    let (audio, audios) = watch::channel(Audio::default());
    let dropped = Arc::new(AtomicU64::new(0));
    let feeds = Feeds {
        inputs,
        audios,
        faces,
        dropped: dropped.clone(),
    };
    let task = tokio::spawn(run(Strip::new(sink, linger, readings), feeds, trace));
    CaptionTask {
        captions: Captions { input, audio, dropped },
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

/// An assistant transcript piece, anchored to the reply audio received so far.
pub(crate) fn piece(position: Position, text: &str, done: bool) {
    let _ = CURRENT.try_with(|captions| {
        let piece = Piece {
            generation: position.generation,
            anchor: position.received,
            text: text.to_owned(),
            done,
            at: Instant::now(),
        };
        if captions.input.try_send(Input::Piece(piece)).is_err() {
            captions.dropped.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// A hand-off, a reset of the reply queue, or a settled reply.
pub(crate) fn mark(position: Position, mark: Mark) {
    let _ = CURRENT.try_with(|captions| match mark {
        Mark::Handed => captions.audio.send_modify(|audio| {
            audio.position = position;
            audio.at = Some(Instant::now());
        }),
        Mark::Reset(reason) => captions.audio.send_modify(|audio| {
            audio.position = position;
            audio.reset = reason;
        }),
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
    dropped: Arc<AtomicU64>,
}

async fn run(mut strip: Strip, mut feeds: Feeds, mut trace: Trace) {
    let mut faces_open = true;
    loop {
        let due = strip.linger_due();
        tokio::select! {
            input = feeds.inputs.recv() => match input {
                Some(Input::Piece(piece)) => {
                    strip.dropped(feeds.dropped.swap(0, Ordering::Relaxed));
                    strip.piece(piece);
                }
                Some(Input::Settled) => strip.settled(Instant::now()),
                None => break,
            },
            changed = feeds.audios.changed() => {
                if changed.is_err() {
                    break;
                }
                let audio = *feeds.audios.borrow_and_update();
                strip.audio(audio, Instant::now());
            }
            changed = feeds.faces.changed(), if faces_open => match changed {
                Ok(()) => {
                    let face = *feeds.faces.borrow_and_update();
                    strip.face(face, Instant::now());
                }
                Err(_) => faces_open = false,
            },
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                strip.linger(Instant::now());
            }
        }
        record(&mut trace, strip.take_rows());
    }
    strip.dropped(feeds.dropped.swap(0, Ordering::Relaxed));
    strip.end(Instant::now());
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
