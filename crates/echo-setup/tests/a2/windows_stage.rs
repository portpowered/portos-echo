use super::*;

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_a2_windows_stage_fresh_install() -> Test {
    let executable = std::env::var_os("ECHO_SETUP_TEST_C1_DRIVER").ok_or("missing prebuilt echo-bridge test")?;
    let baseline = std::env::var_os("ECHO_SETUP_TEST_RAW_BASELINE").is_some();
    let (root, mut options) = fixture(&["--timeout-seconds", "8"])?;
    make_native(&root)?;
    let _service = ready(&root)?;
    seed_device(&root, std::path::Path::new(&executable))?;
    fs::write(root.0.join("windows-text-mode"), b"")?;
    if baseline {
        return raw_staging_baseline(&root, &options).await;
    }
    let config = root.0.join("custom.toml");
    let contents = include_str!("../../../../examples/bridge.echo.toml")
        .replace("session_idle_seconds = 120", "session_idle_seconds = 121")
        .replace('\n', "\r\n");
    fs::write(&config, &contents)?;
    options.config = Some(config);
    assert_eq!(
        run_setup(&root, &options).await?.last().map(String::as_str),
        Some("Doctor: 5/5 device checks passed.")
    );
    assert_native_bytes(&root, "Windows text-mode fake")?;
    let received = fs::read(root.0.join("received-config"))?;
    assert_eq!(received, contents.as_bytes());
    let config: toml::Value = fs::read_to_string(root.0.join("data/local/echo/private/bridge.toml"))?.parse()?;
    assert_eq!(config["live"]["session_idle_seconds"].as_integer(), Some(121));
    assert_eq!(
        config["live"]["credential_file"].as_str(),
        Some("/data/local/echo/private/live.json")
    );
    assert_stage_cleanup(&root)?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn raw_staging_baseline(root: &Scratch, options: &Options) -> Test {
    let actual = install_with_policy(
        options,
        |_| Err(Failure("unexpected_prompt")),
        || Err(Failure("unexpected_wake")),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    assert_eq!(actual, Err(Failure("a2_stage_failed")));
    let offset = fs::read_to_string(root.0.join("text-eof-offset"))?;
    let delivered = fs::read_to_string(root.0.join("raw-frame-length"))?;
    let refusal = fs::read_to_string(root.0.join("transaction-error"))?;
    assert_eq!(offset, "451477");
    assert_eq!(delivered, offset);
    assert_eq!(refusal, "truncated staged release input");
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"0");
    assert_stage_cleanup(root)?;
    writeln!(
        std::io::stdout(),
        "Main raw stdin: Ctrl-Z offset={offset} delivered={delivered} receiver={refusal}"
    )?;
    Ok(())
}

pub(super) fn assert_native_bytes(root: &Scratch, transport: &str) -> Test {
    let staged = fs::read(root.0.join("received-app-server"))?;
    let installed = fs::read(root.0.join("data/local/echo/bin/codex-app-server"))?;
    let sha = integrity::digest(&staged);
    assert_eq!(staged, native_fixture::BINARY_MEMBER);
    assert_eq!(sha, native_fixture::BINARY_SHA);
    assert_eq!(installed, staged);
    let frame = fs::read_to_string(root.0.join("receive-length"))?;
    writeln!(
        std::io::stdout(),
        "{transport}: frame={frame} member={} sha256={sha}",
        staged.len()
    )?;
    Ok(())
}

pub(super) fn assert_stage_cleanup(root: &Scratch) -> Test {
    assert!(
        !fs::read_dir(root.0.join("data/local"))?
            .filter_map(std::result::Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with("echo-setup-"))
    );
    Ok(())
}
