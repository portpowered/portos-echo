use super::Tools;
use crate::{
    bridge_codex::MuseTool,
    bridge_muse::{Access, Muse},
};
use std::sync::Arc;

impl Tools {
    /// Offered while this generation's link holds a pairing and Settings has not withdrawn it.
    pub(in crate::bridge_voice) fn muse_enabled(&self) -> bool {
        self.muse.as_ref().is_some_and(|muse| muse.paired()) && self.muse_access.as_ref().is_none_or(Access::allows)
    }

    pub(super) fn muse_for_call(&self) -> Option<MuseTool> {
        if !self.muse_enabled() {
            return None;
        }
        Some(MuseTool::new(
            self.muse.clone()?,
            self.trace.clone()?,
            self.muse_access.clone(),
        ))
    }

    pub(in crate::bridge_voice) fn with_muse_access(mut self, access: Option<Access>) -> Self {
        self.muse_access = access;
        self
    }

    pub(in crate::bridge_voice) fn with_muse(mut self, muse: Option<Arc<Muse>>) -> Self {
        self.muse = muse;
        self
    }
}
