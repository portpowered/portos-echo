//! The paired page in headless Chromium (`web/screen/tests/e2e/caption-page.mjs`):
//! every change of its caption strip's text, with the time it happened, and
//! screenshots for the visual rubric.
use super::*;
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, Command},
};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web/screen/tests/e2e/caption-page.mjs"
);

/// The strip's text after one change: one entry per line, readings left out.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub(super) at: Instant,
    pub(super) lines: Vec<String>,
    /// Each line's `[text, reading]` ruby pairs.
    pub(super) ruby: Vec<Vec<(String, String)>>,
}

#[derive(Default)]
struct Seen {
    ready: bool,
    shown: Vec<Shown>,
    shots: Vec<String>,
}

pub(super) struct Browser {
    child: Child,
    commands: tokio::sync::Mutex<ChildStdin>,
    seen: Arc<Mutex<Seen>>,
}

impl Browser {
    /// Open the paired page the screen server at `address` serves. It is
    /// ready once its event stream is attached: a caption sent before then
    /// would never reach it.
    pub(super) async fn open(address: std::net::SocketAddr) -> Self {
        let pair = "token%3Dsynthetic-screen-pair";
        let mut url = reqwest::Url::parse("http://127.0.0.1/").unwrap();
        url.set_port(Some(address.port())).unwrap();
        url.set_query(Some(&format!("events=%2Fevents%3F{pair}&actions=%2Factions%3F{pair}")));
        let mut child = Command::new("node")
            .arg(SCRIPT)
            .arg(url.as_str())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("node runs the page; make e2e-captions builds it");
        let seen = Arc::<Mutex<Seen>>::default();
        let stdout = child.stdout.take().unwrap();
        tokio::spawn(read(BufReader::new(stdout), seen.clone()));
        let commands = tokio::sync::Mutex::new(child.stdin.take().unwrap());
        let browser = Self { child, commands, seen };
        browser.wait(|seen| seen.ready).await;
        browser
    }

    pub(super) fn shown(&self) -> Vec<Shown> {
        self.seen.lock().unwrap().shown.clone()
    }

    /// Wait for a change of the strip matching `wanted`.
    pub(super) async fn until(&self, wanted: impl Fn(&Shown) -> bool) -> Shown {
        loop {
            if let Some(shown) = self.shown().into_iter().find(&wanted) {
                return shown;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Wait until the strip has emptied `count` times.
    pub(super) async fn emptied(&self, count: usize) {
        self.wait(|seen| seen.shown.iter().filter(|change| change.lines.is_empty()).count() >= count)
            .await;
    }

    /// Write `web/screen/test-results/e2e-captions/<name>.png`.
    pub(super) async fn shot(&self, name: &str) {
        let mut commands = self.commands.lock().await;
        commands.write_all(format!("shot {name}\n").as_bytes()).await.unwrap();
        commands.flush().await.unwrap();
        drop(commands);
        self.wait(|seen| seen.shots.iter().any(|shot| shot == name)).await;
    }

    pub(super) async fn close(mut self) {
        let mut commands = self.commands.into_inner();
        commands.write_all(b"quit\n").await.unwrap();
        drop(commands);
        assert!(self.child.wait().await.unwrap().success(), "the page closed cleanly");
    }

    async fn wait(&self, done: impl Fn(&Seen) -> bool) {
        while !done(&self.seen.lock().unwrap()) {
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// The page stamps each change with its wall clock; the test reads them on
/// its monotonic clock, through one pair of readings taken together.
async fn read(stdout: BufReader<tokio::process::ChildStdout>, seen: Arc<Mutex<Seen>>) {
    let base = (Instant::now(), wall_ms());
    let mut lines = stdout.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let record: Value = serde_json::from_str(&line).unwrap();
        let mut seen = seen.lock().unwrap();
        match record["kind"].as_str() {
            Some("ready") => seen.ready = true,
            Some("shot") => seen.shots.push(record["name"].as_str().unwrap().to_owned()),
            kind => {
                assert_eq!(kind, Some("strip"), "a known page record");
                let at = record["at"].as_i64().unwrap() - base.1;
                let at = if at >= 0 {
                    base.0 + Duration::from_millis(at.unsigned_abs())
                } else {
                    base.0 - Duration::from_millis(at.unsigned_abs())
                };
                seen.shown.push(Shown {
                    at,
                    lines: serde_json::from_value(record["lines"].clone()).unwrap(),
                    ruby: serde_json::from_value(record["ruby"].clone()).unwrap(),
                });
            }
        }
    }
}

/// The page stamps changes with `Date.now()`, the host's wall clock.
#[allow(clippy::disallowed_methods, reason = "the page's stamps are host wall time")]
fn wall_ms() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// The strip never held more than two lines, nor any of `words`.
pub(super) fn bounded(shown: &[Shown], words: &[&str]) {
    for change in shown {
        assert!(change.lines.len() <= 2, "the strip held {} lines", change.lines.len());
        assert_eq!(change.ruby.len(), change.lines.len(), "one reading list per line");
        for word in words {
            assert!(
                !change.lines.iter().any(|line| line.contains(word)),
                "the strip showed a word it must not"
            );
        }
    }
}

/// Each complete line the strip showed, once, in the order it was completed.
pub(super) fn completed(shown: &[Shown], sentences: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for change in shown {
        for line in &change.lines {
            if sentences.contains(line) && !seen.contains(line) {
                seen.push(line.clone());
            }
        }
    }
    seen
}

/// When the strip first emptied after `from`.
pub(super) fn emptied(shown: &[Shown], from: Instant) -> Instant {
    shown
        .iter()
        .find(|change| change.at >= from && change.lines.is_empty())
        .expect("the strip emptied")
        .at
}
