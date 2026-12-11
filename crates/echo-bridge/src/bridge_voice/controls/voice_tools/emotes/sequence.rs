//! Faces in turn (`show_emotion` `steps`): the first now, the rest each at
//! its turn while nothing newer was asked. A sequence the voice asked for
//! itself starts with her voice, so she can say the words the faces stand
//! for, such as a count, in time with them (owner, 2026-12-11).
use super::{Faces, Step};
use echo_agent_api::ToolResult;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// The voice's own sequence waits this long for her voice before it starts.
const VOICE_WAIT: Duration = Duration::from_millis(2_000);

impl Faces {
    /// Faces in turn: the first now, or once `voice` changes (or after
    /// [`VOICE_WAIT`]), the rest each at its turn.
    pub(super) fn sequence(
        &self,
        steps: &[Step<'_>],
        start: Instant,
        generation: u64,
        voice: Option<watch::Receiver<u64>>,
    ) -> ToolResult {
        let total: u64 = steps.iter().map(|step| step.duration).sum();
        let capped = steps
            .iter()
            .any(|step| step.requested.is_some_and(|requested| requested != step.duration));
        let names: Vec<&str> = steps.iter().map(|step| step.name).collect();
        let owned: Vec<(String, Option<u64>, u64)> = steps
            .iter()
            .map(|step| (step.name.to_owned(), step.requested, step.duration))
            .collect();
        let faces = self.clone();
        if let Some(voice) = voice {
            tokio::spawn(async move { faces.with_voice(owned, voice, generation).await });
        } else {
            self.record("emotion.sequence", json!({ "steps": rows(&owned) }));
            let last = steps.len() - 1;
            if let Err(refused) = self.put(&steps[0], Some((0, last)), start, start, generation) {
                return refused;
            }
            tokio::spawn(async move { faces.play_on(owned, start, generation).await });
        }
        ToolResult {
            content: json!({ "shown": names, "duration_ms": total, "capped": capped }),
            is_error: false,
        }
    }

    /// A voiced sequence: waits for her voice, then plays every step. The
    /// trace says whether her voice started it and how long it waited.
    async fn with_voice(
        self,
        steps: Vec<(String, Option<u64>, u64)>,
        mut voice: watch::Receiver<u64>,
        generation: u64,
    ) {
        let asked = Instant::now();
        let heard = matches!(tokio::time::timeout(VOICE_WAIT, voice.changed()).await, Ok(Ok(())));
        let start = Instant::now();
        let waited = u64::try_from(start.duration_since(asked).as_millis()).unwrap_or(u64::MAX);
        self.record(
            "emotion.sequence",
            json!({ "steps": rows(&steps), "voice": heard, "waited_ms": waited }),
        );
        let (name, requested, duration) = &steps[0];
        let first = Step {
            name,
            requested: *requested,
            duration: *duration,
        };
        if self
            .put(&first, Some((0, steps.len() - 1)), start, start, generation)
            .is_ok()
        {
            self.play_on(steps, start, generation).await;
        }
    }

    /// The steps after the first, each at its turn, while nothing newer was asked.
    async fn play_on(self, steps: Vec<(String, Option<u64>, u64)>, start: Instant, generation: u64) {
        let last = steps.len() - 1;
        let mut at = start;
        for (index, (name, requested, duration)) in steps.iter().enumerate().skip(1) {
            at += Duration::from_millis(steps[index - 1].2);
            tokio::time::sleep_until(at).await;
            let step = Step {
                name,
                requested: *requested,
                duration: *duration,
            };
            if self.put(&step, Some((index, last)), start, at, generation).is_err() {
                return;
            }
        }
    }
}

/// A sequence's steps for the trace: each name and the duration shown.
fn rows(steps: &[(String, Option<u64>, u64)]) -> Vec<Value> {
    steps
        .iter()
        .map(|(name, _, duration)| json!({ "name": name, "duration_ms": duration }))
        .collect()
}
