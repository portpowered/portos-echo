//! T3 API-key install: key bytes cross only adb stdin; `ChatGPT` sign-in is skipped.
use super::*;

const KEY: &str = "dummy-local-only";

fn api_key_fixture(mode: &str) -> Result<(Fixture, PathBuf)> {
    let fixture = Fixture::new()?;
    fs::write(fixture.0.join("windows-text-mode"), b"")?;
    let base = include_str!("../../../../examples/bridge.echo.toml");
    fs::write(
        fixture.0.join("setup-config"),
        base.replace("mode = \"chatgpt\"", &format!("mode = \"{mode}\"")),
    )?;
    fs::write(fixture.0.join("link-state"), "linked")?;
    fs::write(
        fixture.0.join("api-key-status-reply"),
        "echo-install: api-key-status completed\r\n",
    )?;
    let key = fixture.0.join("key ü ' ; $.txt");
    fs::write(&key, format!("{KEY}\r\n"))?;
    Ok((fixture, key))
}

fn assert_key_absent(fixture: &Fixture, output: &Output) {
    let text = format!(
        "{}{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
        fs::read_to_string(fixture.0.join("ledger")).unwrap_or_default()
    );
    assert!(!text.contains(KEY), "API key reached argv or output");
}

#[test]
fn t3_api_key_install_streams_key_skips_chatgpt_and_reports_mode() -> Result {
    let (fixture, key) = api_key_fixture("api_key")?;
    let output = fixture
        .install()
        .arg("--from-dir")
        .arg(fixture.bundle()?)
        .arg("--openai-api-key-file")
        .arg(&key)
        .output()?;
    assert_key_absent(&fixture, &output);
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    assert_eq!(
        result,
        serde_json::json!({"type":"result", "command":"install", "ok":true, "version":"0.2.0", "setup":"complete"})
    );
    assert_eq!(fs::read(fixture.0.join("api-key-input"))?, KEY.as_bytes());
    let calls = fixture.ledger()?;
    let operations: Vec<&String> = calls.iter().filter_map(|args| args.last()).collect();
    let position = |needle: &str| operations.iter().position(|call| call.contains(needle));
    let streamed = position("umask 077 && cat > '/data/local/tmp/echo-setup-").ok_or("key not streamed")?;
    let published = position("--device api-key --source '").ok_or("key not published")?;
    let started = position("--device start").ok_or("bridge not started")?;
    assert!(streamed < published && published < started);
    assert!(operations[published].ends_with("/api-key' --file '/data/local/echo-bridge/private/live.json'"));
    for verb in ["--device ensure-signin", "--device signin", "--device link"] {
        assert_eq!(operations.iter().filter(|call| call.ends_with(verb)).count(), 0);
    }
    assert_eq!(
        operations
            .iter()
            .filter(|call| call.ends_with("--device api-key-status"))
            .count(),
        1
    );
    let status = fixture
        .command()
        .args(["status", "--json", "--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
        .output()?;
    assert_eq!(status.status.code(), Some(0));
    assert_eq!(private_output(&status)?["auth_mode"], "api_key");
    let doctor = fixture
        .command()
        .args(["doctor", "--json", "--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb")])
        .output()?;
    assert_eq!(private_output(&doctor)?["auth_mode"], "api_key");
    Ok(())
}

#[test]
fn t3_api_key_refuses_chatgpt_configs_and_invalid_keys_with_fixed_guidance() -> Result {
    let (fixture, key) = api_key_fixture("chatgpt")?;
    let config = fixture.0.join("chatgpt.toml");
    fs::write(&config, include_str!("../../../../examples/bridge.echo.toml"))?;
    let local = fixture
        .install()
        .arg("--from-dir")
        .arg(fixture.bundle()?)
        .arg("--config")
        .arg(&config)
        .arg("--openai-api-key-file")
        .arg(&key)
        .output()?;
    assert_eq!(private_output(&local)?["error"], "api_key_config_mode_chatgpt");
    assert_eq!(fixture.ledger()?, Vec::<Vec<String>>::new());
    for contents in [b"\n".as_slice(), b"invalid\x1akey\r\n"] {
        fs::write(&key, contents)?;
        let invalid = fixture
            .install()
            .arg("--from-dir")
            .arg(fixture.bundle()?)
            .arg("--openai-api-key-file")
            .arg(&key)
            .output()?;
        assert_eq!(private_output(&invalid)?["error"], "api_key_file_invalid");
        assert_eq!(fixture.ledger()?, Vec::<Vec<String>>::new());
    }
    fs::write(&key, KEY)?;
    let installed = fixture
        .install()
        .arg("--from-dir")
        .arg(fixture.bundle()?)
        .arg("--openai-api-key-file")
        .arg(&key)
        .output()?;
    assert_key_absent(&fixture, &installed);
    let result = private_output(&installed)?;
    assert_eq!(result["error"], "api_key_mode_required");
    assert!(result["fix"].as_str().is_some_and(|fix| fix.contains("--force")));
    assert!(!fixture.0.join("api-key-input").exists());
    let calls = fixture.ledger()?;
    assert!(
        !calls
            .iter()
            .filter_map(|args| args.last())
            .any(|call| call.contains("cat > ") || call.ends_with("--device ensure-signin"))
    );
    Ok(())
}

/// An A2 Echo whose installed config uses `mode`, and a candidate in the other mode.
fn a2_switch_fixture(installed: &str, candidate: &str) -> Result<(Fixture, PathBuf, PathBuf)> {
    let (fixture, key) = api_key_fixture(installed)?;
    let config =
        fs::read_to_string(fixture.0.join("setup-config"))?.replace("/data/local/echo-bridge/", "/data/local/echo/");
    fs::write(fixture.0.join("setup-config"), &config)?;
    fs::write(fixture.0.join("a2-installed"), "0.2.0\n")?;
    fs::write(fixture.0.join("process-user"), "nobody")?;
    fs::write(fixture.0.join("update-response"), "parked 0.2.0\n")?;
    let switched = fixture.0.join("switched.toml");
    let from = format!("mode = \"{installed}\"");
    fs::write(&switched, config.replace(&from, &format!("mode = \"{candidate}\"")))?;
    Ok((fixture, key, switched))
}

fn a2_update(fixture: &Fixture, args: &[&std::ffi::OsStr]) -> Result<Output> {
    Ok(fixture
        .with_adb("update")
        .arg("--from-dir")
        .arg(fixture.bundle()?)
        .args(args)
        .output()?)
}

#[test]
fn t3_a2_forced_update_switches_mode_from_the_config_it_applies() -> Result {
    let (fixture, key, switched) = a2_switch_fixture("chatgpt", "api_key")?;
    let output = a2_update(
        &fixture,
        &[
            "--config".as_ref(),
            switched.as_os_str(),
            "--force".as_ref(),
            "--openai-api-key-file".as_ref(),
            key.as_os_str(),
        ],
    )?;
    assert_key_absent(&fixture, &output);
    let result = private_output(&output)?;
    assert_eq!(output.status.code(), Some(0), "{result}");
    assert_eq!(result["command"], "update");
    assert_eq!(fs::read(fixture.0.join("setup-config"))?, fs::read(&switched)?);
    assert_eq!(fs::read(fixture.0.join("last-private-input"))?, KEY.as_bytes());
    let operations: Vec<String> = fixture
        .ledger()?
        .into_iter()
        .filter_map(|mut args| args.pop())
        .collect();
    let position = |needle: &str| operations.iter().position(|call| call.contains(needle));
    let config = position("--host config-write").ok_or("config not written")?;
    let written = position("--host api-key-write 'live.json'").ok_or("key not written")?;
    assert!(config < written, "the key went to the old config");
    assert!(!operations.iter().any(|call| call.contains("--host ensure-signin")));
    let (fixture, _, back) = a2_switch_fixture("api_key", "chatgpt")?;
    let output = a2_update(&fixture, &["--config".as_ref(), back.as_os_str(), "--force".as_ref()])?;
    assert_eq!(output.status.code(), Some(0), "{}", private_output(&output)?);
    assert_eq!(fs::read(fixture.0.join("setup-config"))?, fs::read(&back)?);
    Ok(())
}

#[test]
fn t3_a2_update_refuses_a_config_it_would_not_apply_before_any_effect() -> Result {
    let (fixture, key, switched) = a2_switch_fixture("chatgpt", "api_key")?;
    for args in [
        vec!["--config".as_ref(), switched.as_os_str()],
        vec![
            "--config".as_ref(),
            switched.as_os_str(),
            "--openai-api-key-file".as_ref(),
            key.as_os_str(),
        ],
    ] {
        let output = a2_update(&fixture, &args)?;
        let result = private_output(&output)?;
        assert_eq!(output.status.code(), Some(1), "{result}");
        assert_eq!(result["error"], "update_config_requires_force");
        assert!(
            result["fix"]
                .as_str()
                .is_some_and(|fix| fix.contains("--force") && fix.contains("Nothing changed"))
        );
        assert_eq!(fixture.ledger()?, Vec::<Vec<String>>::new());
    }
    let output = a2_update(&fixture, &["--openai-api-key-file".as_ref(), key.as_os_str()])?;
    let result = private_output(&output)?;
    assert_eq!(result["error"], "api_key_mode_required");
    assert!(
        result["fix"]
            .as_str()
            .is_some_and(|fix| fix.contains("--config FILE") && fix.contains("--force"))
    );
    assert!(!fixture.0.join("last-private-input").exists());
    Ok(())
}
