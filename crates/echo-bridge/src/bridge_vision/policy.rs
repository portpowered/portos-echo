//! What the call's camera view sends: one user item per new frame, the image
//! with a short label saying it is context and not a request, and a delete
//! for each frame older than the newest `keep`. Pure: no clock, no I/O.
use crate::bridge_endpoint::camera_stream::Frame;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{collections::VecDeque, sync::Arc};

/// The item around the base64 JPEG, with its label and room for a 20-digit sequence.
pub(super) const ENVELOPE: usize = 320;
/// Each frame's label: the image is background, never the user's question.
pub(super) const LABEL: &str = "Camera view, for context only; not a request.";
/// The smallest JPEG budget worth streaming.
pub(super) const MIN_FRAME_BYTES: usize = 4_096;

/// The JPEG budget: the configured cap, or what base64 leaves of one message.
pub(super) fn budget(max_frame_bytes: usize, max_message: usize) -> usize {
    max_frame_bytes.min(max_message.saturating_sub(ENVELOPE) / 4 * 3)
}

pub(super) fn item_id(seq: u64) -> String {
    format!("vis_{seq}")
}

/// The `conversation.item.create` event for one frame, in the documented key
/// order; its delete removes the label with the image.
pub(super) fn item(seq: u64, jpeg: &[u8]) -> String {
    format!(
        r#"{{"type":"conversation.item.create","item":{{"id":"{}","type":"message","role":"user","content":[{{"type":"input_text","text":"{LABEL}"}},{{"type":"input_image","image_url":"data:image/jpeg;base64,{}"}}]}}}}"#,
        item_id(seq),
        STANDARD.encode(jpeg)
    )
}

pub(super) fn delete(seq: u64) -> String {
    format!(r#"{{"type":"conversation.item.delete","item_id":"{}"}}"#, item_id(seq))
}

/// Why a frame was not sent.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Skip {
    /// The same frame or bytes as the last one sent.
    Unchanged,
    /// The item would not fit one data-channel message.
    Oversize,
}

/// The frames the conversation holds, oldest first, and those still to delete.
/// A frame's item number is its sequence in the stream plus the stream's
/// base, so the streams of one call's runs never reuse an item id.
pub(super) struct Policy {
    keep: usize,
    max_message: usize,
    last: Option<Arc<Frame>>,
    base: u64,
    top: Option<u64>,
    kept: VecDeque<u64>,
    stale: VecDeque<u64>,
}

impl Policy {
    pub(super) fn new(keep: usize, max_message: usize) -> Self {
        Self {
            keep: keep.max(1),
            max_message,
            last: None,
            base: 0,
            top: None,
            kept: VecDeque::new(),
            stale: VecDeque::new(),
        }
    }

    /// Whether a frame of this stream was sent yet.
    pub(super) fn started(&self) -> bool {
        self.last.is_some()
    }

    /// A new stream: its numbers start past every item sent before it.
    pub(super) fn restart(&mut self) {
        self.last = None;
        self.base = self.top.map_or(0, |top| top.saturating_add(1));
    }

    fn number(&self, frame: &Frame) -> u64 {
        self.base.saturating_add(frame.seq)
    }

    /// The item to send for the newest frame, or why to skip it.
    pub(super) fn item(&self, frame: &Frame) -> Result<String, Skip> {
        if self
            .last
            .as_ref()
            .is_some_and(|last| last.seq == frame.seq || last.jpeg == frame.jpeg)
        {
            return Err(Skip::Unchanged);
        }
        let item = item(self.number(frame), &frame.jpeg);
        if item.len() > self.max_message {
            return Err(Skip::Oversize);
        }
        Ok(item)
    }

    /// Record a sent frame; frames beyond the newest `keep` become stale.
    pub(super) fn sent(&mut self, frame: Arc<Frame>) {
        let number = self.number(&frame);
        self.top = Some(self.top.map_or(number, |top| top.max(number)));
        self.kept.push_back(number);
        self.last = Some(frame);
        while self.kept.len() > self.keep {
            if let Some(old) = self.kept.pop_front() {
                self.stale.push_back(old);
            }
        }
    }

    /// The oldest frame still to delete.
    pub(super) fn stale(&self) -> Option<u64> {
        self.stale.front().copied()
    }

    pub(super) fn deleted(&mut self) {
        self.stale.pop_front();
    }
}
