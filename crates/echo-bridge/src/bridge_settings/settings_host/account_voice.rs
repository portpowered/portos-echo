//! The `ChatGPT` account's voice (owner, 2026-12-04). Settings shows the voice
//! saved with the account and the account's voice list; an explicit pick there
//! writes it with `account/voiceSettings/write`. That pick is the only write:
//! the bridge never writes the voice at boot, from configuration, on migration
//! or on reconnect. Only the voice owner holds the app server's IO, so it
//! serves each read or write between conversations, and Settings waits for it.
use crate::bridge_trace::Trace;
use echo_codex::{codex_io::RpcIo, codex_rpc::RpcError};
use echo_screen_contract::{
    settings_v1::{SettingsErrorV1, SettingsVersionV1},
    settings_v2::{SettingsErrorV2, SettingsVersionV2},
};
use echo_screen_server::{SettingsOperation, SettingsReply, SettingsRequest};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::watch,
    time::{Instant, timeout},
};

/// What Settings reports while the account's voice cannot be read. Older
/// screens send it back unchanged, so it is accepted as a no-op.
pub(crate) const UNAVAILABLE: &str = "default";
/// A snapshot reads again once the last read is older than this.
const FRESH: Duration = Duration::from_secs(30);
/// How long a pick waits for the voice owner to be between conversations; a
/// pick also ends a retained idle call. With `ANSWER` and its margin it stays
/// inside the screen's 10 s request.
const PICKUP: Duration = Duration::from_secs(4);
/// A snapshot waits less and never ends a call; it shows the last read instead.
const GLANCE: Duration = Duration::from_secs(1);
/// The bound on one app-server request; Settings waits a second longer.
const ANSWER: Duration = Duration::from_secs(4);

pub(crate) const UNREADABLE: &str =
    "codex.voice: the ChatGPT account's voice is unavailable; sign in to ChatGPT and open Settings again";
pub(crate) const UNLISTED: &str = "codex.voice: not one of the ChatGPT account's voices";
pub(crate) const IN_CONVERSATION: &str = "codex.voice: the voice can change between conversations; try again";
pub(crate) const REFUSED: &str = "codex.voice: ChatGPT did not accept the voice change";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Job {
    Read,
    Write(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Listed {
    selected: String,
    voices: Vec<String>,
}

#[derive(Default)]
struct State {
    listed: Option<Listed>,
    read_at: Option<Instant>,
    job: Option<(u64, Job)>,
    urgent: bool,
    taken: bool,
    done: Option<(u64, bool)>,
    next: u64,
}

/// Shared by Settings and the voice owner for the runtime's lifetime. Memory
/// only: nothing here is saved, so a restart never repeats a write.
#[derive(Clone)]
pub(crate) struct AccountVoice {
    state: watch::Sender<State>,
    trace: Option<Trace>,
}

impl AccountVoice {
    pub(crate) fn new(trace: Option<Trace>) -> Self {
        Self {
            state: watch::channel(State::default()).0,
            trace,
        }
    }

    /// The voice and choices a Settings snapshot reports. The current voice is
    /// always among the choices; unreadable reports `default` alone.
    pub(crate) fn values(&self) -> (String, Vec<String>) {
        match &self.state.borrow().listed {
            Some(listed) => {
                let mut voices = listed.voices.clone();
                if !voices.contains(&listed.selected) {
                    voices.push(listed.selected.clone());
                }
                (listed.selected.clone(), voices)
            }
            None => (UNAVAILABLE.into(), vec![UNAVAILABLE.into()]),
        }
    }

    /// Read again when the last read is stale. `readable` is false while
    /// signed out or in `api_key` mode, which have no account voice. Never writes.
    pub(crate) async fn refresh(&self, readable: bool) {
        self.read(readable, GLANCE).await;
    }

    async fn read(&self, readable: bool, pickup: Duration) {
        if !readable {
            self.state.send_if_modified(|state| {
                state.read_at = None;
                state.listed.take().is_some()
            });
            return;
        }
        let fresh = self.state.borrow().read_at.is_some_and(|at| at.elapsed() < FRESH);
        if !fresh {
            let _ = self.run(Job::Read, pickup).await;
        }
    }

    /// An explicit Settings pick, the only path that writes the account voice.
    /// `default` (an older screen) and the current voice are no-ops.
    /// # Errors
    /// A fixed Settings message when the voice cannot be read, is not listed,
    /// the owner is in a conversation, or `ChatGPT` refuses the write.
    pub(crate) async fn pick(&self, voice: &str, readable: bool) -> Result<(), &'static str> {
        if voice == UNAVAILABLE {
            return Ok(());
        }
        // The snapshot that showed the choices has read them; ChatGPT checks again.
        if self.state.borrow().listed.is_none() || !readable {
            self.read(readable, PICKUP).await;
        }
        match &self.state.borrow().listed {
            None => return Err(UNREADABLE),
            Some(listed) if listed.selected == voice => return Ok(()),
            Some(listed) if !listed.voices.iter().any(|name| name == voice) => return Err(UNLISTED),
            Some(_) => (),
        }
        self.run(Job::Write(voice.into()), PICKUP).await
    }

    async fn run(&self, job: Job, pickup: Duration) -> Result<(), &'static str> {
        let mut id = 0;
        let queued = self.state.send_if_modified(|state| {
            if state.job.is_some() {
                return false;
            }
            state.next = state.next.wrapping_add(1);
            id = state.next;
            state.job = Some((id, job));
            state.urgent = pickup >= PICKUP;
            state.taken = false;
            true
        });
        if !queued {
            return Err(IN_CONVERSATION);
        }
        // Each watch borrow ends with its statement, before the next send.
        let mut watch = self.state.subscribe();
        let taken = matches!(timeout(pickup, watch.wait_for(|state| state.taken)).await, Ok(Ok(_)));
        if !taken && self.withdraw(id, false) {
            return Err(IN_CONVERSATION);
        }
        let answered = |state: &State| state.done.is_some_and(|(done, _)| done == id);
        let ok = matches!(
            timeout(ANSWER + Duration::from_secs(1), watch.wait_for(answered)).await,
            Ok(Ok(state)) if state.done.is_some_and(|(_, ok)| ok)
        );
        self.withdraw(id, true);
        if ok { Ok(()) } else { Err(REFUSED) }
    }

    /// Remove job `id`; untaken only, unless the owner never reported.
    fn withdraw(&self, id: u64, taken: bool) -> bool {
        self.state.send_if_modified(|state| {
            let current = state.job.as_ref().is_some_and(|(job, _)| *job == id);
            if current && (taken || !state.taken) {
                state.job = None;
                state.taken = false;
                return true;
            }
            false
        })
    }

    async fn queued(&self) -> Taken {
        let mut watch = self.state.subscribe();
        loop {
            // `self` holds the sender, so the channel stays open.
            let _ = watch.wait_for(|state| state.job.is_some() && !state.taken).await;
            if let Some(taken) = self.take() {
                return taken;
            }
        }
    }

    async fn interrupts(&self) {
        let mut watch = self.state.subscribe();
        let _ = watch
            .wait_for(|state| state.job.is_some() && state.urgent && !state.taken)
            .await;
    }

    fn take(&self) -> Option<Taken> {
        let mut taken = None;
        self.state.send_if_modified(|state| {
            if state.taken {
                return false;
            }
            taken.clone_from(&state.job);
            state.taken = taken.is_some();
            state.taken
        });
        taken.map(|(id, job)| Taken {
            voice: self.clone(),
            id,
            job,
        })
    }

    fn settle(&self, id: u64, job: &Job, outcome: Result<Option<Listed>, &'static str>) {
        let ok = outcome.is_ok();
        self.state.send_modify(|state| {
            match (job, outcome) {
                (Job::Read, Ok(listed)) => (state.listed, state.read_at) = (listed, Some(Instant::now())),
                (Job::Read, Err(_)) => (state.listed, state.read_at) = (None, None),
                (Job::Write(voice), Ok(_)) => {
                    if let Some(listed) = &mut state.listed {
                        listed.selected.clone_from(voice);
                    }
                }
                // Read again before the next pick: ChatGPT may hold either voice.
                (Job::Write(_), Err(_)) => state.read_at = None,
            }
            state.done = Some((id, ok));
        });
    }

    /// Report the account's voice and choices in a Settings snapshot.
    pub(crate) fn project(&self, reply: &mut SettingsReply) {
        let (voice, voices) = self.values();
        match reply {
            SettingsReply::Snapshot(snapshot) => {
                (snapshot.settings.codex.voice, snapshot.allowed_voices) = (voice, voices);
            }
            SettingsReply::SnapshotV2(snapshot) => {
                (snapshot.settings.codex.voice, snapshot.allowed_voices) = (voice, voices);
            }
            _ => (),
        }
    }

    fn record(&self, event: &str, fields: Value) {
        if let Some(trace) = &self.trace {
            let _ = trace.clone().record(event, None, fields);
        }
    }
}

/// A read or write the voice owner has taken; it always reports an outcome.
pub(crate) struct Taken {
    voice: AccountVoice,
    id: u64,
    job: Job,
}

impl Taken {
    /// Serve the job on the idle app-server IO. A refused or timed-out request
    /// is an outcome for Settings, never a voice failure; a broken transport
    /// surfaces on the owner's next IO step.
    pub(crate) async fn serve<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(self, io: &mut RpcIo<R, W>) {
        let outcome = match &self.job {
            Job::Read => {
                let result = request(io, "account/voiceSettings/read", &()).await;
                let outcome = result.and_then(|value| listed(&value).ok_or("malformed"));
                self.voice.record(
                    "voice_settings.read",
                    match &outcome {
                        Ok(listed) => json!({"outcome":"ok","listed":listed.voices.len()}),
                        Err(reason) => json!({"outcome":"failed","reason":reason}),
                    },
                );
                outcome.map(Some)
            }
            Job::Write(voice) => {
                let result = request(io, "account/voiceSettings/write", &json!({ "voice": voice })).await;
                self.voice.record(
                    "voice_settings.write",
                    match &result {
                        Ok(_) => json!({"outcome":"ok","voice":voice}),
                        Err(reason) => json!({"outcome":"failed","voice":voice,"reason":reason}),
                    },
                );
                result.map(|_| None)
            }
        };
        self.voice.settle(self.id, &self.job, outcome);
    }
}

async fn request<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    io: &mut RpcIo<R, W>,
    method: &str,
    params: &impl serde::Serialize,
) -> Result<Value, &'static str> {
    let id = io.begin_request(method, params).map_err(|_| "unavailable")?;
    match timeout(ANSWER, io.wait_reply(&id)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(RpcError::Remote(_) | RpcError::RemoteTransient(_))) => Err("refused"),
        Ok(Err(RpcError::Deadline)) => Err("timeout"),
        Ok(Err(_)) => Err("unavailable"),
        Err(_) => {
            io.cancel(&id);
            Err("timeout")
        }
    }
}

/// `{"selected": id, "voices": [{"voice": id, "name": label}]}`. Voice ids are
/// public names; anything else is refused rather than shown or traced.
fn listed(value: &Value) -> Option<Listed> {
    let name = |value: &Value| {
        value
            .as_str()
            .filter(|name| {
                (1..=32).contains(&name.len())
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            })
            .map(String::from)
    };
    let voices = value["voices"]
        .as_array()?
        .iter()
        .map(|option| name(&option["voice"]))
        .collect::<Option<Vec<_>>>()?;
    Some(Listed {
        selected: name(&value["selected"])?,
        voices,
    })
}

/// Before commit: a snapshot reads a stale voice again, and a save's voice
/// pick is written. `None` when the request picks no voice.
pub(crate) async fn prepare(
    voice: &AccountVoice,
    readable: bool,
    request: &SettingsRequest,
) -> Option<Result<(), &'static str>> {
    if request.reads_voice() {
        voice.refresh(readable).await;
    }
    let pick = request.voice_pick()?.to_owned();
    Some(voice.pick(&pick, readable).await)
}

/// At commit: a refused pick refuses the whole save. A written one leaves the
/// rest of the patch to the settings host, which keeps no voice of its own.
/// # Errors
/// The refusal as the save's own validation reply.
pub(crate) fn admit(
    operation: SettingsOperation,
    picked: Option<Result<(), &'static str>>,
) -> Result<SettingsOperation, Box<SettingsReply>> {
    match (operation, picked) {
        (SettingsOperation::Save(_), Some(Err(message))) => Err(Box::new(SettingsReply::Invalid(SettingsErrorV1 {
            version: SettingsVersionV1,
            message: message.into(),
        }))),
        (_, Some(Err(message))) => Err(Box::new(SettingsReply::InvalidV2(SettingsErrorV2 {
            version: SettingsVersionV2,
            message: message.into(),
        }))),
        (SettingsOperation::Save(mut patch), Some(Ok(()))) => {
            if let Some(codex) = &mut patch.settings.codex {
                codex.voice = UNAVAILABLE.into();
            }
            Ok(SettingsOperation::Save(patch))
        }
        (SettingsOperation::SaveV2(mut patch), Some(Ok(()))) => {
            if let Some(codex) = &mut patch.settings.codex
                && codex.voice.is_some()
            {
                codex.voice = Some(UNAVAILABLE.into());
            }
            Ok(SettingsOperation::SaveV2(patch))
        }
        (operation, _) => Ok(operation),
    }
}

/// The voice owner's next job, once Settings has queued one.
pub(crate) async fn next() -> Taken {
    match super::openai_account::voice() {
        Some(voice) => voice.queued().await,
        None => std::future::pending().await,
    }
}

/// A pick's job ends a retained idle call, so the owner can serve it.
pub(crate) async fn waiting() {
    match super::openai_account::voice() {
        Some(voice) => voice.interrupts().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "account_voice_tests.rs"]
mod tests;
