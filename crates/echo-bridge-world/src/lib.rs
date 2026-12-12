//! Layer 1 of the echo-bridge binary (ADR 0056): the session World, the trace that records
//! through it, and the screen model the voice path drives: the presentation, captions, reply
//! lips and the face catalog. It depends only on `echo-bridge-core` below it, never on
//! `echo-bridge`.
pub mod bridge_pacing;
pub mod bridge_presentation;
pub mod bridge_screen;
pub mod bridge_trace;
pub mod bridge_world;
pub mod clock_receipt;
pub mod faces;

pub use echo_bridge_core::Error;
use echo_bridge_core::{bridge_time, media};
