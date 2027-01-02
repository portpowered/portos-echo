//! Per-runtime prompt state, scoped alongside the configured voice owner.
//! No payloads or nominated paths enter diagnostics or traces.
use crate::{Error, bridge_trace::Trace};
use echo_config::{LIVE_INSTRUCTIONS, RUNNER_INSTRUCTIONS};
use std::{
    cell::RefCell,
    future::Future,
    path::{Path, PathBuf},
};

mod storage;

tokio::task_local! {
    static CURRENT: RefCell<Option<Prompts>>;
}

struct Prompt {
    kind: &'static str,
    text: String,
    missing: bool,
    reported: bool,
}

struct Prompts {
    dir: PathBuf,
    runner: Prompt,
    voice: Prompt,
}

/// # Errors
/// The work's own error, or an unreadable prompts directory.
pub async fn scope<T>(home: Option<&Path>, work: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    scope_retained(home, None, work).await
}

/// Recovery starts with accepted text, even if a later external edit is invalid.
/// Normal call admission still reloads disk and refuses invalid replacements.
///
/// # Errors
/// The work's own error, or an unreadable prompts directory.
pub async fn scope_retained<T>(
    home: Option<&Path>,
    retained: Option<echo_screen_contract::settings_v1::PromptTextsV1>,
    work: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let prompts = match (home, retained) {
        (Some(home), Some(text)) => Some(Prompts {
            dir: home.join("prompts"),
            runner: Prompt::retained("runner", text.runner),
            voice: Prompt::retained("voice", text.voice),
        }),
        (home, None) => home.map(Prompts::open).transpose()?,
        (None, Some(_)) => return Err(Error::Input),
    };
    CURRENT.scope(RefCell::new(prompts), work).await
}

impl Prompts {
    fn open(home: &Path) -> Result<Self, Error> {
        let dir = home.join("prompts");
        crate::notes_files::root_named(home, "prompts", true)
            .map_err(|_| Error::Prompt("home.dir: directory unavailable"))?;
        Ok(Self {
            runner: Prompt::open(&dir, "runner")?,
            voice: Prompt::open(&dir, "voice")?,
            dir,
        })
    }
}

impl Prompt {
    fn retained(kind: &'static str, text: String) -> Self {
        Self {
            kind,
            text,
            missing: false,
            reported: false,
        }
    }

    fn default_text(kind: &str) -> &'static str {
        if kind == "runner" {
            RUNNER_INSTRUCTIONS
        } else {
            LIVE_INSTRUCTIONS
        }
    }

    fn open(dir: &Path, kind: &'static str) -> Result<Self, Error> {
        let text = read(&dir.join(format!("{kind}.md"))).map_err(|reason| startup_error(kind, reason))?;
        let missing = text.is_none();
        Ok(Self {
            kind,
            text: text.unwrap_or_else(|| Self::default_text(kind).into()),
            missing,
            reported: false,
        })
    }

    fn publish(&mut self, trace: &mut Trace) -> Result<(), Error> {
        if self.missing && !self.reported {
            trace.record("prompt.defaulted", None, serde_json::json!({"prompt": self.kind}))?;
            self.reported = true;
        }
        Ok(())
    }

    fn reload(&mut self, dir: &Path, trace: &mut Trace) -> Result<(), Error> {
        let changed = match read(&dir.join(format!("{}.md", self.kind))) {
            Ok(text) => {
                self.missing = text.is_none();
                let text = text.unwrap_or_else(|| Self::default_text(self.kind).into());
                let changed = text != self.text;
                self.text = text;
                self.publish(trace)?;
                changed
            }
            Err(reason) => {
                trace.record(
                    "prompt.reload_refused",
                    None,
                    serde_json::json!({"prompt": self.kind, "reason": reason}),
                )?;
                false
            }
        };
        // Only a short digest of the admitted text: never its bytes or path.
        trace.record(
            "prompt.applied",
            None,
            serde_json::json!({"prompt": self.kind, "digest": digest(&self.text), "changed": changed}),
        )
    }

    /// A valid file that differs from this call's admitted text. A refused edit
    /// is not a change, since the next admission would keep the admitted text.
    fn stale(&self, dir: &Path) -> bool {
        read(&dir.join(format!("{}.md", self.kind)))
            .is_ok_and(|text| text.as_deref().unwrap_or(Self::default_text(self.kind)) != self.text)
    }
}

/// The first 8 hex digits of the text's SHA-256: `sha256sum` of the file agrees.
#[must_use]
pub fn digest(text: &str) -> String {
    use sha2::Digest;
    use std::fmt::Write;
    let mut hex = String::with_capacity(8);
    for byte in sha2::Sha256::digest(text.as_bytes()).iter().take(4) {
        // Writing to a String cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// True once either prompt file holds valid text that the open call did not
/// admit, such as a `prompt_write` during this run. The call then ends after
/// its run, so the next wake admits a new call with the new prompts. Codex's
/// app server offers no way to replace a live call's or a thread's instructions.
#[must_use]
pub fn changed() -> bool {
    CURRENT
        .try_with(|current| {
            current
                .borrow()
                .as_ref()
                .is_some_and(|prompts| prompts.runner.stale(&prompts.dir) || prompts.voice.stale(&prompts.dir))
        })
        .unwrap_or(false)
}

/// The settings snapshot starts from the runtime's accepted cache, never a
/// second filesystem read that could admit an edit after startup validation.
///
/// # Errors
/// Outside a prompt scope.
pub fn accepted() -> Result<echo_screen_contract::settings_v1::PromptTextsV1, Error> {
    CURRENT
        .try_with(|current| {
            let current = current.borrow();
            let prompts = current.as_ref().ok_or(Error::Input)?;
            Ok(echo_screen_contract::settings_v1::PromptTextsV1 {
                voice: prompts.voice.text.clone(),
                runner: prompts.runner.text.clone(),
            })
        })
        .unwrap_or(Err(Error::Input))
}

/// # Errors
/// The trace cannot be written.
pub fn publish(trace: &mut Trace) -> Result<(), Error> {
    CURRENT
        .try_with(|current| {
            if let Some(prompts) = current.borrow_mut().as_mut() {
                prompts.runner.publish(trace)?;
                prompts.voice.publish(trace)?;
            }
            Ok(())
        })
        .unwrap_or(Ok(()))
}

/// # Errors
/// An invalid prompt on disk, or the trace cannot be written.
pub fn snapshot(runner: &str, voice: &str, trace: &mut Option<Trace>) -> Result<(String, String), Error> {
    CURRENT
        .try_with(|current| {
            let mut current = current.borrow_mut();
            let Some(prompts) = current.as_mut() else {
                return Ok((runner.into(), voice.into()));
            };
            let trace = trace.as_mut().ok_or(Error::Trace)?;
            prompts.runner.reload(&prompts.dir, trace)?;
            prompts.voice.reload(&prompts.dir, trace)?;
            Ok((prompts.runner.text.clone(), prompts.voice.text.clone()))
        })
        .unwrap_or_else(|_| Ok((runner.into(), voice.into())))
}

fn read(path: &Path) -> Result<Option<String>, &'static str> {
    let home = path.parent().and_then(Path::parent).ok_or("unreadable")?;
    let kind = path.file_stem().and_then(|name| name.to_str()).ok_or("unreadable")?;
    storage::read(home, storage::Kind::parse(kind)?).map_err(|code| match code {
        "symlink" | "io" => "unreadable",
        other => other,
    })
}

/// Read the effective validated base prompt, without an admission clock suffix.
///
/// # Errors
/// A fixed reason for an unknown prompt or an unreadable file.
pub fn read_base(home: &Path, which: &str) -> Result<String, &'static str> {
    with_base(home, which, std::convert::identity)
}

/// Inspect the current base under the tool writer lock. Settings can compare
/// a revision and commit through its own atomic writer before releasing it.
/// The action must not call back into the prompt tool store.
///
/// # Errors
/// A fixed reason for an unknown prompt or an unreadable file.
pub fn with_base<T>(home: &Path, which: &str, action: impl FnOnce(String) -> T) -> Result<T, &'static str> {
    let kind = storage::Kind::parse(which)?;
    storage::inspect(home, kind, |text| {
        action(text.unwrap_or_else(|| Prompt::default_text(which).into()))
    })
    .map_err(prompt_error)
}

/// The shared tool/settings mutation path. No active snapshot is modified.
///
/// # Errors
/// A fixed reason for an unknown prompt, an invalid text or a failed write.
pub fn write_base(home: &Path, which: &str, content: &str) -> Result<(), &'static str> {
    storage::write(home, storage::Kind::parse(which)?, content).map_err(prompt_error)
}

fn prompt_error(code: &'static str) -> &'static str {
    match code {
        "empty" | "oversized" | "invalid_utf8" => "invalid_prompt",
        other => other,
    }
}

fn startup_error(kind: &str, reason: &str) -> Error {
    let message = match (kind, reason) {
        ("runner", "empty") => "prompts/runner.md: empty prompt",
        ("runner", "oversized") => "prompts/runner.md: prompt exceeds 32768 bytes",
        ("runner", "invalid_utf8") => "prompts/runner.md: invalid UTF-8",
        ("runner", "not_regular") => "prompts/runner.md: expected regular file",
        ("runner", _) => "prompts/runner.md: unreadable prompt",
        (_, "empty") => "prompts/voice.md: empty prompt",
        (_, "oversized") => "prompts/voice.md: prompt exceeds 32768 bytes",
        (_, "invalid_utf8") => "prompts/voice.md: invalid UTF-8",
        (_, "not_regular") => "prompts/voice.md: expected regular file",
        _ => "prompts/voice.md: unreadable prompt",
    };
    Error::Prompt(message)
}

#[cfg(test)]
mod tests;
