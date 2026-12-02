//! Fixed byte totals from the selected lifecycle owner, including partial failure.
use super::disk_preflight::unsigned;
use crate::{Cancellation, Failure, Result, adb::Adb};

const FAILED: Failure = Failure("reclaim_failed");
const CLASSES: [&str; 5] = [
    "codex-home/.tmp",
    "codex-home/cache",
    "codex-home/logs_*.sqlite",
    "bridge.log rotations",
    "bridge.trace rotations",
];

pub(super) async fn run(
    adb: &Adb,
    mut instruct: impl FnMut(&str) -> Result<()>,
    cancelled: &Cancellation,
) -> Result<()> {
    cancelled.until(async { Ok(()) }).await?;
    // Stop and unlink are one owner operation. Drain the transport on cancellation.
    let (success, frame) = adb.script("reclaim-caches").await.map_err(|_| FAILED)?;
    if !success && frame == "stop_failed\n" {
        return Err(Failure("stop_failed"));
    }
    let totals = totals(&frame).ok_or(FAILED)?;
    let mut removed: Vec<_> = CLASSES
        .into_iter()
        .zip(totals)
        .filter(|&(_, bytes)| bytes != 0)
        .collect();
    removed.sort_by_key(|&(_, bytes)| std::cmp::Reverse(bytes));
    let items: Vec<_> = removed
        .into_iter()
        .map(|(class, bytes)| format!("{class} {bytes} bytes"))
        .collect();
    if items.is_empty() {
        instruct("Reclaimed caches: 0 bytes.")?;
    } else {
        instruct(&format!("Reclaimed caches: {}.", items.join(", ")))?;
    }
    if !success {
        return Err(FAILED);
    }
    cancelled.until(async { Ok(()) }).await
}

fn totals(frame: &str) -> Option<[u64; CLASSES.len()]> {
    let mut lines = frame.lines();
    let mut totals = [0; CLASSES.len()];
    for (class, bytes) in CLASSES.into_iter().zip(&mut totals) {
        let (label, value) = lines.next()?.split_once('=')?;
        if label != class {
            return None;
        }
        *bytes = unsigned(value)?;
    }
    lines.next().is_none().then_some(totals)
}
