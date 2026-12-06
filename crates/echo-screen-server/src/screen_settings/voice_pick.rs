//! The account voice values the bridge settles before commit: a snapshot reads
//! it, and an explicit save picks it.
use super::{SettingsOperation, SettingsRequest};

impl SettingsRequest {
    /// A settings snapshot reports the `ChatGPT` account's current voice.
    #[must_use]
    pub fn reads_voice(&self) -> bool {
        matches!(
            self.operation,
            SettingsOperation::Snapshot | SettingsOperation::SnapshotV2 { .. }
        )
    }

    /// A save's `codex.voice`. The bridge writes the `ChatGPT` account's voice
    /// for it before committing the rest; nothing else is exposed early.
    #[must_use]
    pub fn voice_pick(&self) -> Option<&str> {
        match &self.operation {
            SettingsOperation::Save(patch) => patch.settings.codex.as_ref().map(|codex| codex.voice.as_str()),
            SettingsOperation::SaveV2(patch) => patch.settings.codex.as_ref()?.voice.as_deref(),
            _ => None,
        }
    }
}
