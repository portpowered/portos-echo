//! Faces in turn (`show_emotion` `steps`): the first now, the rest each at
//! its turn while nothing newer was asked. A sequence the voice asked for
//! itself follows her voice instead (owner, 2026-12-11): it starts when she
//! does and each next face comes with her next word, so she can say what the
//! faces stand for, such as a count, in time with them at her own pace.
use super::{Faces, STEP_OVERLAP, Step};
use echo_agent_api::ToolResult;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long a voiced step waits for her voice past its own duration before it
/// goes on without her (and how long the first waits for her to start).
const VOICE_WAIT: Duration = Duration::from_millis(2_000);

/// A step's place in its sequence; `voice` on a voiced sequence says whether
/// her voice brought this step (else its wait ran out).
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub(super) index: usize,
    pub(super) last: usize,
    pub(super) voice: Option<bool>,
}

impl Place {
    /// How long a face outlasts its duration so the next one replaces it
    /// rather than the idle face: a voiced step may wait for her voice too.
    pub(super) fn overlap(self) -> Duration {
        match (self.index < self.last, self.voice) {
            (false, _) => Duration::ZERO,
            (true, None) => STEP_OVERLAP,
            (true, Some(_)) => STEP_OVERLAP + VOICE_WAIT,
        }
    }
}

type Owned = Vec<(String, Option<u64>, u64)>;

impl Faces {
    /// Faces in turn: the first now and the rest each at its turn, or, with
    /// `voice` (her words, `Spoken`), each with her next word.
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
        let owned: Owned = steps
            .iter()
            .map(|step| (step.name.to_owned(), step.requested, step.duration))
            .collect();
        let faces = self.clone();
        if let Some(voice) = voice {
            tokio::spawn(async move { faces.follow(owned, voice, generation).await });
        } else {
            self.record("emotion.sequence", json!({ "steps": rows(&owned) }));
            let place = Place {
                index: 0,
                last: steps.len() - 1,
                voice: None,
            };
            if let Err(refused) = self.put(&steps[0], Some(place), start, start, generation) {
                return refused;
            }
            tokio::spawn(async move { faces.play_on(owned, start, generation).await });
        }
        ToolResult {
            content: json!({ "shown": names, "duration_ms": total, "capped": capped }),
            is_error: false,
        }
    }

    /// A voiced sequence: each face with her next word (`Spoken`: her mouth
    /// opening after a pause, from the screen's lip sync, a little ahead of
    /// the sound). The first waits at most [`VOICE_WAIT`]; a later step she
    /// leaves unspoken goes on [`VOICE_WAIT`] after its own duration.
    async fn follow(self, steps: Owned, mut voice: watch::Receiver<u64>, generation: u64) {
        let asked = Instant::now();
        let mut said = *voice.borrow_and_update();
        let mut due = asked + VOICE_WAIT;
        let mut start = asked;
        for index in 0..steps.len() {
            let heard = loop {
                if *voice.borrow_and_update() != said {
                    said = said.wrapping_add(1);
                    break true;
                }
                match tokio::time::timeout_at(due, voice.changed()).await {
                    Ok(Ok(())) => (),
                    Ok(Err(_)) => {
                        tokio::time::sleep_until(due).await;
                        break false;
                    }
                    Err(_) => break false,
                }
            };
            let at = Instant::now();
            if index == 0 {
                start = at;
                let waited = u64::try_from(at.duration_since(asked).as_millis()).unwrap_or(u64::MAX);
                self.record(
                    "emotion.sequence",
                    json!({ "steps": rows(&steps), "voice": heard, "waited_ms": waited }),
                );
            }
            let (name, requested, duration) = &steps[index];
            let step = Step {
                name,
                requested: *requested,
                duration: *duration,
            };
            let place = Place {
                index,
                last: steps.len() - 1,
                voice: Some(heard),
            };
            if self.put(&step, Some(place), start, at, generation).is_err() {
                return;
            }
            due = at + Duration::from_millis(*duration) + VOICE_WAIT;
        }
    }

    /// The steps after the first, each at its turn, while nothing newer was asked.
    async fn play_on(self, steps: Owned, start: Instant, generation: u64) {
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
            let place = Place {
                index,
                last,
                voice: None,
            };
            if self.put(&step, Some(place), start, at, generation).is_err() {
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
