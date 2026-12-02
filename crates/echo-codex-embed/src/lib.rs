//! In-process Codex app-server adapter for Echo.
#![cfg(feature = "embedded")]

mod generation;
mod startup;
mod transport;

pub use generation::Embedded;
