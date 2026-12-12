//! The pack's thinking face while the runner works (owner, 2026-12-04:
//! "technically thinking should be yes"). Delegated work publishes the
//! existing Thinking state, whose pack clip eases in, loops and eases out; the
//! page draws it only once the work has lasted 400 ms, and a pack without a
//! thinking state keeps its idle face. An open picture, video or map keeps the
//! screen. A `show_emotion` face covers Thinking and gives it back when it
//! ends. `emotion.auto` rows carry the name and whether it went on or off.
use super::{MouthActivity, View};
use crate::Error;
use serde_json::json;

impl View<'_> {
    pub(super) fn show_thinking(&mut self) -> Result<(), Error> {
        if self.screen.surface_open() {
            return Ok(());
        }
        self.mouth = MouthActivity::Thinking;
        if !std::mem::replace(&mut self.auto_thinking, true) {
            self.trace.record(
                "emotion.auto",
                self.run.as_deref(),
                json!({"name":"thinking","on":true}),
            )?;
        }
        self.screen.presentation.thinking()
    }

    /// The work's face gives way: to the reply, a pause, mute or the run's end.
    pub(super) fn thinking_off(&mut self) -> Result<(), Error> {
        if std::mem::take(&mut self.auto_thinking) {
            self.trace.record(
                "emotion.auto",
                self.run.as_deref(),
                json!({"name":"thinking","on":false}),
            )?;
        }
        Ok(())
    }
}
