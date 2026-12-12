//! The voice owner's stdout receipts: one JSON line per event.
use crate::Error;
use serde_json::json;
use std::io::Write;

/// # Errors
/// Stdout is closed.
pub fn publish(event: &str, run: Option<&str>) -> Result<(), Error> {
    let mut value = json!({"event":event});
    if let Some(id) = run {
        value["run_id"] = id.into();
    }
    writeln!(std::io::stdout(), "{value}")
        .and_then(|()| std::io::stdout().flush())
        .map_err(|_| Error::Control)
}
