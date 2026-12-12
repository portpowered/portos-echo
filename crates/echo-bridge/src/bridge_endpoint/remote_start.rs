//! The remote start, its deadlines and its first text turn moved to
//! `bridge_wake::admission::remote_start`, and opening the call with that turn to the call
//! (`MediaCall::start_with_opening`) (ADR 0056); the paths here keep working.
pub(crate) use crate::bridge_wake::admission::remote_start::*;
