use super::*;
use crate::codex_tmp::{
    self, API_HOME, API_MARKER, API_TMP, AUTH, CAPABILITIES, LINK_PATHS, LOOKALIKE, PAIRING, PRIMARY_MARKER, TMP,
    assert_frame,
};
use std::os::unix::fs::{PermissionsExt as _, symlink};

const FORK: &str = "data/local/echo-bridge/private";
const DEFAULT: &str = "sh -s -- --device install-capacity a2";
const STRICT: &str = "sh -s -- --device install-capacity a2 strict-tmp";
const STRICT_API: &str = "sh -s -- --device install-capacity a2 strict-api-tmp";

fn fixture(aliases: bool) -> Result<Fixture> {
    let fixture = Fixture::without_setup()?;
    let private = fixture.0.join(FORK);
    codex_tmp::seed_tmp(&private, aliases)?;
    fs::write(private.join("codex-home/auth.json"), AUTH)?;
    fs::write(private.join(PRIMARY_MARKER), b"")?;
    fs::write(private.join("screen-pairing.txt"), PAIRING)?;
    let df = fixture.0.join("df");
    fs::write(
        &df,
        "#!/bin/sh\ntest \"$1 $2\" = '-k /data/local' || exit 1\nprintf 'header\ndata 2000000 0 %s 0%% /data\n' \"${ECHO_SETUP_TEST_FREE_KIB:?}\"\n",
    )?;
    fs::set_permissions(df, fs::Permissions::from_mode(0o700))?;
    fs::write(fixture.0.join("free-kib"), "1022200")?;
    Ok(fixture)
}

fn probe(fixture: &Fixture, route: &[&str]) -> io::Result<Output> {
    codex_tmp::probe(&fixture.0, route)
}

fn assert_refused(output: &Output) {
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"");
}

#[test]
fn t3_install_disk_preflight_prunes_only_the_exact_carry_source() -> Result {
    let fixture = fixture(true)?;
    let frame = |route: &[&str], carry, markers| assert_frame(&probe(&fixture, route)?, 1_022_200, carry, markers);
    frame(&["a2"], 71, [true, false])?;
    assert_refused(&probe(&fixture, &["a2", "strict-tmp"])?);
    frame(&["legacy"], 0, [false; 2])?;
    let lookalike = fixture.0.join(FORK).join("codex-home/credentials/tmp");
    fs::create_dir_all(&lookalike)?;
    fs::write(lookalike.join("retained"), b"retained")?;
    frame(&["a2"], 79, [true, false])?;
    fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
    frame(&["a2"], 0, [false; 2])?;
    let private = fixture.0.join(FORK);
    fs::rename(private.join(TMP), private.join("tmp-destination"))?;
    symlink(private.join("tmp-destination"), private.join(TMP))?;
    assert_refused(&probe(&fixture, &["a2"])?);
    writeln!(
        io::stdout(),
        "exact tmp link with retained target: exit=1 stdout=empty stderr=empty"
    )?;
    Ok(())
}

fn verified_bundle(fixture: &Fixture, capabilities: usize, carry_limit: u64) -> Result<(PathBuf, u64)> {
    let bundle = fixture.bundle()?;
    native(&bundle)?;
    let mut image = b"synthetic candidate".to_vec();
    image.extend(CAPABILITIES[..capabilities].concat());
    fs::write(bundle.join("bin/echo-bridge"), &image)?;
    let manifest_path = bundle.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    manifest["files"]["bin/echo-bridge"] = digest(&image).into();
    let mut bytes = serde_json::to_vec(&manifest)?;
    let others = fs::metadata(bundle.join("bin/codex-app-server"))?.len() * 2
        + fs::metadata(bundle.join("bin/cacert.pem"))?.len() * 2
        + fs::metadata(bundle.join("examples/bridge.echo.toml"))?.len();
    let release = 8 * 1024 - carry_limit;
    bytes.resize(usize::try_from(release - others)? - 3 * image.len(), b' ');
    fs::write(manifest_path, bytes)?;
    Ok((bundle, release))
}

fn assert_install_refused(fixture: &Fixture, bundle: PathBuf, error: &str, probes: &[&str]) -> Result {
    let output = fixture.install().arg("--from-dir").arg(bundle).output()?;
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(private_output(&output)?["error"], error);
    let calls = fixture.ledger()?;
    assert_eq!(calls.len(), 3 + probes.len(), "{calls:?}");
    assert_eq!(calls[0], ["devices"]);
    assert!(calls[1][3].starts_with("for p in /data/local/echo/bin/.install "));
    assert_eq!(calls[2][3], "id -ru && id -u");
    assert_eq!(
        calls[3..].iter().map(|call| call[3].as_str()).collect::<Vec<_>>(),
        probes
    );
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_historical_candidates_with_strict_tmp() -> Result {
    for v1 in [false, true] {
        for aliases in [true, false] {
            let fixture = fixture(aliases)?;
            let (bundle, release) = verified_bundle(&fixture, usize::from(v1), 81)?;
            fs::write(fixture.0.join("free-kib"), (64 * 1024 + 8).to_string())?;
            let error = if aliases {
                "device_space_unverified"
            } else {
                "insufficient_device_space"
            };
            assert_install_refused(&fixture, bundle, error, &[DEFAULT, STRICT])?;
            writeln!(
                io::stdout(),
                "historical v1={v1} aliases={aliases}: release={release}, strict request=1, error={error}, writes=0"
            )?;
        }
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_observes_both_managed_homes() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(FORK);
    let frame = |carry, markers| assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, carry, markers);
    codex_tmp::seed_api_home(&private, true, true)?;
    frame(93, [true, true])?;
    codex_tmp::set_api_home_setgid(&private)?;
    writeln!(io::stdout(), "Capacity for the mode-2700 API-key home")?;
    frame(93, [true, true])?;
    for tmp in [TMP, API_TMP] {
        codex_tmp::assert_scratch(&private.join(tmp), true)?;
    }
    codex_tmp::assert_api_state(&private, b"memo", true)?;
    assert_eq!(fs::read(private.join("codex-home/auth.json"))?, AUTH);
    assert_eq!(fs::read(private.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(fs::read(private.join(PRIMARY_MARKER))?, b"");
    fs::remove_file(private.join(codex_tmp::API_AUTH))?;
    frame(85, [true, true])?;
    codex_tmp::assert_api_state(&private, b"memo", false)?;
    fs::write(private.join(codex_tmp::API_AUTH), b"api-auth")?;
    let lookalike = private.join(LOOKALIKE);
    fs::create_dir_all(lookalike.parent().ok_or("lookalike parent")?)?;
    fs::write(&lookalike, b"retained")?;
    frame(101, [true, true])?;
    assert_eq!(fs::read(&lookalike)?, b"retained");
    fs::remove_file(lookalike)?;
    fs::remove_dir_all(private.join(TMP))?;
    frame(93, [false, true])?;
    assert_frame(&probe(&fixture, &["legacy"])?, 1_022_200, 0, [false; 2])?;
    fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
    frame(0, [false; 2])?;
    writeln!(
        io::stdout(),
        "capacity preserved both sets of source aliases, targets and retained bytes"
    )?;
    Ok(())
}

#[test]
fn t3_install_disk_preflight_counts_an_unmanaged_api_lookalike() -> Result {
    let fixture = fixture(true)?;
    let private = fixture.0.join(FORK);
    codex_tmp::seed_api_home(&private, false, true)?;
    fs::remove_file(private.join(API_MARKER))?;
    assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 94, [true, false])?;
    fs::write(private.join(API_MARKER), b"api-owner\n")?;
    fs::set_permissions(private.join(API_HOME), fs::Permissions::from_mode(0o755))?;
    assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 104, [true, false])?;
    codex_tmp::assert_scratch(&private.join(API_TMP), false)?;
    Ok(())
}

#[test]
fn t3_install_disk_preflight_rechecks_primary_only_candidate_with_strict_api_tmp() -> Result {
    for (aliases, error) in [(true, "device_space_unverified"), (false, "insufficient_device_space")] {
        let fixture = fixture(true)?;
        let private = fixture.0.join(FORK);
        codex_tmp::seed_api_home(&private, aliases, true)?;
        let (bundle, release) = verified_bundle(&fixture, 2, 100)?;
        let free = 64 * 1024 + 8;
        fs::write(fixture.0.join("free-kib"), free.to_string())?;
        assert_frame(&probe(&fixture, &["a2"])?, free, 93, [true, true])?;
        let strict = probe(&fixture, &["a2", "strict-api-tmp"])?;
        if aliases {
            assert_refused(&strict);
        } else {
            assert_frame(&strict, free, 104, [true, false])?;
        }
        assert_install_refused(&fixture, bundle, error, &[DEFAULT, STRICT_API])?;
        codex_tmp::assert_scratch(&private.join(TMP), true)?;
        codex_tmp::assert_scratch(&private.join(API_TMP), aliases)?;
        writeln!(
            io::stdout(),
            "V1+V2 aliases={aliases}: release={release}, strict-api-tmp request=1, error={error}, writes=0"
        )?;
    }
    Ok(())
}

#[test]
fn t3_install_disk_preflight_refuses_retained_and_root_links() -> Result {
    let unmanaged = "codex-home-api-key/tmp/alias";
    for fault in LINK_PATHS.into_iter().chain([unmanaged]) {
        let fixture = fixture(true)?;
        let (bundle, _) = verified_bundle(&fixture, 3, 100)?;
        let private = fixture.0.join(FORK);
        codex_tmp::seed_api_home(&private, fault != unmanaged, true)?;
        if fault == unmanaged {
            fs::remove_file(private.join(API_MARKER))?;
        }
        let (link, target, sentinel) = codex_tmp::inject_link(&private, fault)?;
        assert_refused(&probe(&fixture, &["a2"])?);
        assert_install_refused(&fixture, bundle, "device_space_unverified", &[DEFAULT])?;
        if matches!(fault, API_HOME | API_TMP) {
            fs::create_dir_all(fixture.0.join("data/local/echo/private"))?;
            writeln!(io::stdout(), "Retained A2 private with unused fork link at {fault}")?;
            assert_frame(&probe(&fixture, &["a2"])?, 1_022_200, 0, [false; 2])?;
        }
        assert_eq!(fs::read_link(link)?, target);
        assert_eq!(fs::read(sentinel)?, AUTH);
        writeln!(
            io::stdout(),
            "{fault:?} under private: probe exit=1 stdout=empty stderr=empty, device_space_unverified, writes=0, link and target unchanged"
        )?;
    }
    Ok(())
}
