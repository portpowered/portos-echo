//! The voice admission hub moved to `bridge_wake::admission` (ADR 0056); its paths here keep working.
pub(crate) use crate::bridge_wake::admission::{
    CURRENT, Ended, ParkChanges, Voice, close_requested, ending, local_scope, not_found, start_waiting, unavailable,
};
