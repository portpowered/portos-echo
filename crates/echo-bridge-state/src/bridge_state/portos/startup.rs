//! What a start does with the Port OS grant the last process left: serve it,
//! confirm a staged copy with one issuer refresh, or discard it.
//!
//! Only the issuer's refusal of a refresh (`invalid_grant`) is a definitive
//! answer about a grant. A fence that no commit followed says that a refresh,
//! a restore or an unlink began; it does not say how it ended. A refresh the
//! issuer did not answer, a status that is not a refusal, a process killed
//! mid-request or a boot whose network or clock was not ready leaves either the
//! grant (served again) or the write-ahead record without it (recovered from the
//! copy committed at that generation). The issuer's next answer decides: a
//! spent refresh is refused, and only that unlinks.
use super::{Binding, Boot, Guard, Policy, Status, current_binding, digest, key, policy, read_backup, stage};
use crate::bridge_state::{layout::Layout, store_io};
use echo_mcp_auth::GrantRecord;
use std::io;

/// The start-up action, with the guard's generation for the grant owner.
pub(super) fn prepare(layout: &Layout) -> io::Result<(Boot, Option<u64>)> {
    let Some(guard) = Guard::read(layout) else {
        return Ok((Boot::Ordinary, None));
    };
    let generation = Some(guard.generation);
    let Some(binding) = &layout.portos else {
        return Ok((Boot::Ordinary, generation));
    };
    let live = store_io::read_file(&binding.path)?;
    let outcome = match guard.state {
        Status::Blocked | Status::Attempted => unresolved(layout, binding, &guard, live.as_deref())?,
        Status::Staged => staged(layout, binding, guard, live.as_deref())?,
        Status::Eligible => eligible(layout, binding, live.as_deref())?,
    };
    Ok((outcome, generation))
}

/// A fence no commit followed. A linked live grant serves, or is confirmed
/// again when it is the copy an earlier start attempted. A live record of the
/// fenced generation without its grant is the write-ahead of a refresh that
/// met no refusal: the copy committed at that generation is staged again. A
/// deliberate unlink and a refused restore removed that copy first. A missing
/// or damaged record says nothing about its generation, so it stays unlinked.
fn unresolved(layout: &Layout, binding: &Binding, guard: &Guard, live: Option<&[u8]>) -> io::Result<Boot> {
    let Some(record) = live
        .and_then(|bytes| GrantRecord::read(bytes).ok())
        .filter(|record| binding.matches(record))
    else {
        return Ok(Boot::Ordinary);
    };
    if record.linked {
        let attempted =
            guard.state == Status::Attempted && live.is_some_and(|bytes| guard.matches(bytes, record.generation));
        return Ok(if attempted { Boot::Confirm } else { Boot::Ordinary });
    }
    if record.generation == Some(guard.generation) {
        return recover(layout, binding, guard);
    }
    Ok(Boot::Ordinary)
}

/// Stage the last-good copy committed at the guard's generation and confirm it.
fn recover(layout: &Layout, binding: &Binding, guard: &Guard) -> io::Result<Boot> {
    let Some(copy) = key(layout).and_then(|key| read_backup(layout, &layout.current().join(key)).ok().flatten()) else {
        return Ok(Boot::Ordinary);
    };
    let committed = GrantRecord::read(&copy)
        .is_ok_and(|record| record.linked && binding.matches(&record) && record.generation == Some(guard.generation));
    if !committed || current_binding(layout).as_ref() != Some(binding) {
        return Ok(Boot::Ordinary);
    }
    let guard = Guard {
        grant_sha256: Some(digest(&copy)),
        ..*guard
    };
    let guard = stage(layout, binding, guard, &copy)?;
    staged(layout, binding, guard, Some(&copy))
}

fn staged(layout: &Layout, binding: &Binding, mut guard: Guard, live: Option<&[u8]>) -> io::Result<Boot> {
    let Some(bytes) = live else { return Ok(Boot::Ordinary) };
    let Ok(record) = GrantRecord::read(bytes) else {
        return Ok(Boot::Ordinary);
    };
    if !record.linked || !binding.matches(&record) {
        return Ok(Boot::Ordinary);
    }
    if guard.matches(bytes, record.generation) {
        guard.state = Status::Attempted;
        guard.save(layout)?;
        Ok(Boot::Confirm)
    } else if record.generation <= Some(guard.generation) {
        Ok(Boot::Discard)
    } else {
        Ok(Boot::Ordinary)
    }
}

fn eligible(layout: &Layout, binding: &Binding, live: Option<&[u8]>) -> io::Result<Boot> {
    let Some(key) = key(layout) else {
        return Ok(Boot::Ordinary);
    };
    let Some(candidate) = read_backup(layout, &layout.current().join(key)).ok().flatten() else {
        return Ok(Boot::Ordinary);
    };
    if let Policy::Restore(guard) = policy(layout, binding, &candidate, live) {
        let guard = stage(layout, binding, guard, &candidate)?;
        return staged(layout, binding, guard, Some(&candidate));
    }
    Ok(Boot::Ordinary)
}
