//! A key or an app's secret: typed without echo at a terminal, or one line of
//! piped stdin. Never an argument, an environment variable or a file path.
use crate::{Failure, Result};
use echo_contracts::secret::Secret;
use std::io::{self, BufRead, IsTerminal as _, Write as _};

/// The contract's longest key or app secret.
const LIMIT: usize = 4096;
const INVALID: Failure = Failure("connection_input_invalid");
const NO_PROMPT: Failure = Failure("connection_prompt_unavailable");

/// `what` is a fixed phrase, such as "Key". Dropping this future puts the
/// terminal's echo back.
pub(super) async fn read(what: &'static str) -> Result<Secret<String>> {
    if !io::stdin().is_terminal() {
        return typed().await;
    }
    let prompt = || {
        let mut terminal = io::stderr().lock();
        let _ = write!(terminal, "{what} (not shown as you type): ").and_then(|()| terminal.flush());
    };
    let secret = hidden::read(prompt).await;
    let _ = writeln!(io::stderr());
    secret
}

async fn typed() -> Result<Secret<String>> {
    // A waiting terminal or pipe must not keep the CLI alive after its deadline.
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = sender.send(line(io::stdin().lock()));
        })
        .map_err(|_| INVALID)?;
    receiver.await.map_err(|_| INVALID)?
}

/// One line of visible ASCII without spaces, which is what the bridge takes.
fn line(reader: impl BufRead) -> Result<Secret<String>> {
    let mut bytes = Vec::new();
    let read = reader.take(LIMIT as u64 + 3).read_until(b'\n', &mut bytes);
    let bytes = Secret::new(bytes);
    read.map_err(|_| INVALID)?;
    let text = std::str::from_utf8(bytes.expose()).map_err(|_| INVALID)?;
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    if text.is_empty() || text.len() > LIMIT || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(INVALID);
    }
    Ok(Secret::new(text.to_owned()))
}

#[cfg(not(windows))]
mod hidden {
    use super::{NO_PROMPT, Result, Secret};
    use std::process::{Command, Stdio};

    /// The terminal without echo, until this is dropped.
    struct Quiet;

    impl Quiet {
        fn start() -> Result<Self> {
            if stty("-echo") { Ok(Self) } else { Err(NO_PROMPT) }
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            stty("echo");
        }
    }

    /// `stty` acts on its stdin, which is this terminal.
    fn stty(mode: &str) -> bool {
        Command::new("stty")
            .arg(mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    pub(super) async fn read(prompt: impl FnOnce()) -> Result<Secret<String>> {
        let _quiet = Quiet::start()?;
        prompt();
        super::typed().await
    }
}

#[cfg(windows)]
mod hidden {
    use super::{INVALID, NO_PROMPT, Result, Secret};
    use std::{path::PathBuf, process::Stdio};
    use tokio::io::AsyncReadExt as _;

    /// Turning a console's echo off needs a system call, so Windows' own
    /// PowerShell reads the keys. They come back on its stdout pipe only.
    const KEYS: &str = "$t = New-Object Text.StringBuilder; \
        while ($true) { \
            $k = [Console]::ReadKey($true); \
            if ($k.Key -eq 'Enter') { break } \
            if ($k.Key -eq 'Backspace') { if ($t.Length) { $t.Length -= 1 } } \
            elseif ($k.KeyChar -ge ' ') { [void]$t.Append($k.KeyChar) } \
        }; \
        [Console]::Out.Write($t.ToString())";

    pub(super) async fn read(prompt: impl FnOnce()) -> Result<Secret<String>> {
        let root = std::env::var_os("SystemRoot").ok_or(NO_PROMPT)?;
        let shell = PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut child = tokio::process::Command::new(shell)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", KEYS])
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| NO_PROMPT)?;
        prompt();
        let mut bytes = Vec::new();
        let output = child.stdout.take().ok_or(NO_PROMPT)?;
        let read = output.take(super::LIMIT as u64 + 3).read_to_end(&mut bytes).await;
        let bytes = Secret::new(bytes);
        read.map_err(|_| INVALID)?;
        if !child.wait().await.is_ok_and(|status| status.success()) {
            return Err(NO_PROMPT);
        }
        super::line(bytes.expose().as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_without_spaces_is_taken_and_anything_else_refused() {
        for bytes in [
            &b"SYNTHETIC_VALUE"[..],
            b"SYNTHETIC_VALUE\r\n",
            b"SYNTHETIC_VALUE\nmore",
        ] {
            assert_eq!(line(bytes).unwrap().expose(), "SYNTHETIC_VALUE");
        }
        let longest = [b'x'; LIMIT];
        assert_eq!(
            line(&[&longest[..], b"\r\n"].concat()[..]).unwrap().expose().len(),
            LIMIT
        );
        for bytes in [&b""[..], b"\n", b"two words", b"\xFF", b"bell\x07", &[b'x'; LIMIT + 1]] {
            assert_eq!(line(bytes).err(), Some(INVALID));
        }
    }
}
