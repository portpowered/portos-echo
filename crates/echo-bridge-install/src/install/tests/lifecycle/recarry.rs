//! T3 re-carry of the fork's credentials into an A2 release that never ran.

use super::*;
use crate::install::{host::recarry, payload};

const A2: &str = "data/local/echo/private";
const FORK: &str = "data/local/echo-bridge/private";
const AUTH: &str = "codex-home/auth.json";
const GRANT: &str = "portos/grant.json";
const GENERATION: &str = "last-good/20261123T120700Z";

fn auth(last_refresh: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "auth_mode": "chatgpt",
        "tokens": {"refresh_token": format!("chain at {last_refresh}")},
        "last_refresh": last_refresh,
    }))
    .unwrap()
}

fn grant(generation: u64) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"grant_generation": generation, "grant": {"refresh_token": generation}}))
        .unwrap()
}

/// An installed release that never ran, whose carried credentials the fork
/// refreshed afterwards. Last-good holds the carried (now dead) copies.
fn carried(fork_auth: &[u8], fork_grant: &[u8]) -> Fixture {
    let mut fixture = Fixture::new(true);
    assert_eq!(fixture.call(false), Ok("installed"));
    let stale_auth = auth("2026-11-23T12:06:31.5Z");
    for (path, bytes) in [
        (format!("{A2}/{AUTH}"), stale_auth.as_slice()),
        (format!("{A2}/{GRANT}"), &grant(4)),
        (format!("{A2}/last-good/current/{AUTH}"), &stale_auth),
        (format!("{A2}/last-good/current/{GRANT}"), &grant(4)),
        (format!("{A2}/{GENERATION}/{AUTH}"), &stale_auth),
        (format!("{A2}/snapshots/operator/{AUTH}"), &stale_auth),
        (format!("{FORK}/{AUTH}"), fork_auth),
        (format!("{FORK}/{GRANT}"), fork_grant),
    ] {
        fixture.write(&path, bytes);
    }
    fixture
}

/// `ensure-signin` with a status that admits only the live end of each chain.
/// Returns the carry count and the account children it ran.
fn ensure_signin(fixture: &Fixture, stops: &mut Vec<usize>) -> Result<(usize, Vec<&'static str>)> {
    let files = files(fixture.root.path());
    let receipt = transaction::active_receipt(&files)?;
    let a2 = payload::check_private_dir(&files, &files.path(A2))?;
    let mut count = 0;
    let mut children = Vec::new();
    recarry::ensure_signin(
        || {
            count = recarry::run(&files, &receipt, &a2, || {
                stops.push(stops.len());
                Ok(if stops.len() == 1 { 3 } else { 0 })
            })?;
            Ok(count)
        },
        |child| {
            children.push(child);
            Ok(child == "signin" || [AUTH, GRANT].iter().all(|path| live(fixture, path)))
        },
    )?;
    Ok((count, children))
}

fn live(fixture: &Fixture, path: &str) -> bool {
    fs::read(fixture.path(format!("{A2}/{path}"))).unwrap() == fs::read(fixture.path(format!("{FORK}/{path}"))).unwrap()
}

fn read(fixture: &Fixture, path: &str) -> Option<Vec<u8>> {
    fs::read(fixture.path(path)).ok()
}

#[test]
fn t3_a2_device_ensure_signin_recarries_newer_fork_credentials_and_drops_last_good() {
    let fresh_auth = auth("2026-12-03T12:04:31.123456Z");
    let fixture = carried(&fresh_auth, &grant(9));
    let mut stops = Vec::new();

    assert_eq!(ensure_signin(&fixture, &mut stops), Ok((2, vec!["status"])));

    // The fork stopped before the copy and stayed stopped through it.
    assert_eq!(stops, [0, 1]);
    assert_eq!(read(&fixture, &format!("{A2}/{AUTH}")), Some(fresh_auth.clone()));
    assert_eq!(read(&fixture, &format!("{A2}/{GRANT}")), Some(grant(9)));
    let carried = fs::metadata(fixture.path(format!("{A2}/{AUTH}"))).unwrap();
    assert_eq!(carried.mode() & 0o7777, 0o600);
    OWNERS.with(|owners| assert_eq!(owners.lock().unwrap()[&carried.ino()], (9999, 9999)));
    // No last-good set can bring the dead chain back; operator snapshots stay.
    for set in ["last-good/current", GENERATION] {
        for path in [AUTH, GRANT] {
            assert_eq!(read(&fixture, &format!("{A2}/{set}/{path}")), None, "{set}/{path}");
        }
    }
    assert_eq!(
        read(&fixture, &format!("{A2}/snapshots/operator/{AUTH}")),
        Some(auth("2026-11-23T12:06:31.5Z"))
    );
    assert!(!fixture.path("data/local/echo/bin/.install/.credential-carry").exists());

    // Carried once: a second sign-in check finds nothing newer and stops nothing.
    let mut again = Vec::new();
    assert_eq!(ensure_signin(&fixture, &mut again), Ok((0, vec!["status"])));
    assert_eq!(again, Vec::<usize>::new());
}

#[test]
fn t3_a2_device_ensure_signin_keeps_a2_credentials_the_fork_does_not_lead() {
    let fixture = carried(&auth("2026-11-23T12:06:31.5Z"), &grant(3));
    fixture.write(&format!("{FORK}/{AUTH}"), &auth("2026-11-01T00:00:00Z"));
    let before = snapshot(fixture.root.path());
    let mut stops = Vec::new();

    // Nothing newer: no stop, no change, and the dead chain still needs sign-in.
    assert_eq!(ensure_signin(&fixture, &mut stops), Ok((0, vec!["status", "signin"])));
    assert_eq!(stops, Vec::<usize>::new());
    assert_eq!(snapshot(fixture.root.path()), before);

    // A fork credential that does not say how fresh it is never wins.
    fixture.write(&format!("{FORK}/{AUTH}"), br#"{"last_refresh":"yesterday"}"#);
    assert_eq!(ensure_signin(&fixture, &mut stops), Ok((0, vec!["status", "signin"])));
    assert_eq!(stops, Vec::<usize>::new());
}

#[test]
fn t3_a2_device_ensure_signin_recarries_only_into_the_first_release() {
    let mut fixture = carried(&auth("2026-12-03T12:04:31Z"), &grant(9));
    seed_selection(fixture.root.path(), "current", false, 0);
    stage_upgrade(&fixture, "0.2.1");
    assert_eq!(
        action(&mut fixture, Action::Update("/data/local/stage")),
        Ok("parked 0.2.1".to_owned())
    );
    let before = snapshot(fixture.root.path());
    let mut stops = Vec::new();

    assert_eq!(ensure_signin(&fixture, &mut stops), Ok((0, vec!["status", "signin"])));
    assert_eq!(stops, Vec::<usize>::new());
    assert_eq!(snapshot(fixture.root.path()), before);
}

#[test]
fn t3_a2_device_ensure_signin_fails_when_the_fork_restarts_during_the_carry() {
    let fixture = carried(&auth("2026-12-03T12:04:31Z"), &grant(9));
    let files = files(fixture.root.path());
    let receipt = transaction::active_receipt(&files).unwrap();
    let a2 = payload::check_private_dir(&files, &files.path(A2)).unwrap();

    let result = recarry::run(&files, &receipt, &a2, || Ok(1));

    assert_eq!(result, Err("fork restarted during credential carry"));
}

/// The carry above and `config-write`/`api-key-write` share this replace: a
/// fresh `CORE` 0600 inode, and no temp left under the install work directory
/// whether or not the rename lands.
#[test]
fn t3_a2_device_private_replace_lands_an_owner_only_core_inode_and_clears_its_temp() {
    let mut fixture = Fixture::new(false);
    assert_eq!(fixture.call(false), Ok("installed"));
    let files = files(fixture.root.path());
    let target = files::open_dir(&fixture.path(A2)).unwrap();
    let temp = fixture.path("data/local/echo/bin/.install/.account-write");
    let failed = ("replace private file", "sync private file");
    let path = fixture.path(format!("{A2}/{}", layout::CONFIG));
    fixture.write(&format!("{A2}/{}", layout::CONFIG), b"previous");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let before = fs::metadata(&path).unwrap().ino();

    assert_eq!(
        files.replace_private(".account-write", &target, layout::CONFIG, b"replaced", failed),
        Ok(())
    );
    let replaced = fs::metadata(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"replaced");
    assert_eq!(replaced.mode() & 0o7777, 0o600);
    assert_ne!(replaced.ino(), before);
    OWNERS.with(|owners| assert_eq!(owners.lock().unwrap()[&replaced.ino()], (9999, 9999)));
    assert!(!temp.exists());

    // A rename that cannot land reports it, keeps the target, and still clears the temp.
    fs::create_dir_all(fixture.path(format!("{A2}/blocked/child"))).unwrap();
    assert_eq!(
        files.replace_private(".account-write", &target, "blocked", b"lost", failed),
        Err("replace private file")
    );
    assert!(fixture.path(format!("{A2}/blocked/child")).is_dir());
    assert!(!temp.exists());
}
