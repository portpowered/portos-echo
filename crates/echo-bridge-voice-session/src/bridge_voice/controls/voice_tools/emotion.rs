//! The voice tools' side of the runner's faces: their guidance and the
//! realtime voice's own `show_emotion`. The face catalog itself,
//! [`Faces`], is in `echo-bridge-world` (ADR 0056).
use super::Tools;
#[cfg(test)]
pub(crate) use echo_bridge_world::faces::Art;
pub(crate) use echo_bridge_world::faces::{Faces, TOOLS};

impl Tools {
    /// The faces' guidance joins whatever prompts were admitted, so an owner
    /// prompt file that predates the tool cannot leave it unused.
    pub(super) fn append_faces(&self, runner: &mut String, voice: &mut String) {
        if let Some(faces) = &self.faces {
            runner.push_str("\n\n");
            runner.push_str(echo_config::RUNNER_EMOTION_GUIDANCE);
            voice.push_str("\n\n");
            voice.push_str(if faces.shows_itself() {
                echo_config::REALTIME_EMOTION_GUIDANCE
            } else {
                echo_config::LIVE_EMOTION_GUIDANCE
            });
        }
    }

    /// The voice's own tools on a realtime (v2) call.
    pub(in crate::bridge_voice) fn client_tools(&self) -> Vec<crate::bridge_codex::ClientTool> {
        let mut tools = Vec::new();
        if self.realtime
            && let Some(timers) = &self.timers
        {
            tools.extend(timers.client_tools());
        }
        let Some(faces) = self.faces.clone().filter(Faces::shows_itself) else {
            return tools;
        };
        let run = move |arguments: String| {
            let faces = faces.clone();
            async move { faces.direct(&arguments).await }
        };
        tools.push(crate::bridge_codex::ClientTool::new(Faces::spec(), run));
        tools
    }

    pub(super) fn faces(&self) -> Option<Faces> {
        self.faces.clone()
    }
}

#[cfg(test)]
#[path = "emotion_tests.rs"]
mod tests;
