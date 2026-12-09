//! What the caption strip takes in: transcript pieces, the reply audio's
//! position, and the annotator that adds each line's readings.
use crate::bridge_mcp::bridge_presentation::Face;
use echo_ruby::Annotator;
use echo_screen_contract::caption::{CaptionEvent, CaptionSegment};
use echo_screen_server::CaptionSent;
use echo_sub_pacer::Position;
use std::future::Future;
use tokio::time::Instant;

/// Adds each line's language and readings. Both annotators are pure and
/// never fail; a line's text never changes.
pub(crate) type Readings = &'static (dyn Annotator + Sync);

/// Where caption events go. Sending may wait for the screen: only the caption
/// task sends, never the voice path.
pub(crate) trait CaptionSink: Send + Sync + 'static {
    /// How many screens took the event, and whether any screen asked for it.
    fn send(&self, event: &CaptionEvent) -> impl Future<Output = CaptionSent> + Send;
}

/// What cleared the strip. Only the screen leaving the face and the call's
/// end do: the last event stays through the user's turn, a barge-in and the
/// end of its reply until the next reply's first event replaces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The screen shows mute.
    Mute,
    /// The call ended.
    End,
    /// A link code, sign-in, error or approval covers the face.
    Hidden,
}

impl Reason {
    pub(super) const ALL: [Self; 3] = [Self::Mute, Self::End, Self::Hidden];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Mute => "mute",
            Self::End => "end",
            Self::Hidden => "hidden",
        }
    }
}

/// Why the pacer threw its queue away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reset {
    /// A barge-in: the cut reply's words never show, and what shows stays.
    Cut,
    /// The call ended or a new one began: the strip clears.
    End,
}

/// The reply audio as the pacer last reported it: its position, what reset
/// it last, and when the last hand-off happened.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Audio {
    pub(crate) position: Position,
    pub(crate) reset: Reset,
    pub(crate) at: Option<Instant>,
    /// Frames of this generation handed while the screen did not show the
    /// face. The words said over them never show, however late this value
    /// and the face's return reach the caption task.
    pub(crate) quiet: u64,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            position: Position::default(),
            reset: Reset::End,
            at: None,
            quiet: 0,
        }
    }
}

impl Audio {
    /// A hand-off at `position`, `at`, while the screen showed `face`.
    pub(crate) fn handed(&mut self, position: Position, face: Face, at: Instant) {
        self.moved(position);
        self.at = Some(at);
        if face != Face::Shown {
            self.quiet = position.handed;
        }
    }

    /// The pacer threw its queue away.
    pub(crate) fn reset(&mut self, position: Position, reset: Reset) {
        self.moved(position);
        self.reset = reset;
    }

    fn moved(&mut self, position: Position) {
        if position.generation != self.position.generation {
            self.quiet = 0;
        }
        self.position = position;
    }
}

/// One assistant transcript piece and the reply audio received before it.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(crate) generation: u64,
    pub(crate) anchor: u64,
    pub(crate) text: String,
    pub(crate) done: bool,
    pub(crate) at: Instant,
    /// What the screen showed when the voice loop received the text.
    pub(crate) face: Face,
}

/// The segments' text, in order, is exactly `text`.
pub(super) fn spells(segments: &[CaptionSegment], text: &str) -> bool {
    let mut rest = text;
    for segment in segments {
        match rest.strip_prefix(segment.text()) {
            Some(after) => rest = after,
            None => return false,
        }
    }
    rest.is_empty()
}
