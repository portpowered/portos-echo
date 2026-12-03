use super::*;
use codex_tmp::{API_HOME, API_MEMO, LOOKALIKE, PRIMARY_MARKER, SCRATCH_BIN};

pub(super) async fn run(root: &Scratch, options: &mut Options, historical: bool) -> Test {
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    let scratch = source.join(TMP).join(SCRATCH_BIN);
    options.command = "rollback".into();
    if historical {
        seed_historical_preimage(root, &source, &scratch)?;
    }
    fs::write(&scratch, b"changed scratch")?;
    if historical {
        refuse_handback(
            root,
            options,
            b"legacy private or home data diverged; fork rollback refused",
        )
        .await?;
        fs::write(&scratch, b"elevenbytes")?;
    } else {
        let sentinel = active.join("codex-home/auth.json");
        let link = active.join(TMP);
        symlink(&sentinel, &link)?;
        refuse_handback(root, options, b"open install file").await?;
        assert_eq!(fs::read(&sentinel)?, AUTH);
        assert_eq!(fs::read_link(&link)?, sentinel);
        fs::remove_file(link)?;
    }
    codex_tmp::seed_tmp(&active, true)?;
    fs::write(active.join("codex-home/auth.json"), b"updated")?;
    rollback(root, options).await?;
    assert_eq!(fs::read(source.join("codex-home/auth.json"))?, b"updated");
    assert_eq!(fs::read(source.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(private_entries(&source)?, (2, 0));
    assert!(!source.join(TMP).exists());
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"2");
    writeln!(
        std::io::stdout(),
        "handback historical={historical}: 2 retained byte matches, 0 tmp entries, 2 synthetic boots including install"
    )?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_hands_back_managed_api_home() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    for (with_auth, managed) in [(true, true), (false, true), (false, false)] {
        let (root, mut options) = dual_fixture(&executable, &markers)?;
        let source = root.0.join(FORK).join("private");
        let active = root.0.join(A2).join("private");
        codex_tmp::seed_api_home(&source, managed, with_auth)?;
        if !managed {
            fs::remove_file(source.join(API_MARKER))?;
        }
        if with_auth {
            codex_tmp::set_api_home_setgid(&source)?;
            writeln!(std::io::stdout(), "Native mode-2700 API-key home fixture")?;
            install_api_mode(&root, &mut options).await?;
        } else {
            write(&source.join(LOOKALIKE), b"retained")?;
            codex_tmp::assert_frame(
                &codex_tmp::probe(&root.0, &["a2"])?,
                1_022_200,
                if managed { 93 } else { 94 },
                [true, managed],
            )?;
            install(&root, &mut options).await?;
        }
        assert_active_copy(&root, &source, &active, with_auth, managed)?;
        options.command = "rollback".into();
        if managed {
            if with_auth {
                assert_dual_refusals(&root, &options, &source, &active).await?;
            }
            for tmp in [TMP, API_TMP] {
                fs::write(source.join(tmp).join(SCRATCH_BIN), b"changed source scratch")?;
            }
            codex_tmp::seed_api_home(&active, true, with_auth)?;
            if with_auth {
                codex_tmp::set_api_home_setgid(&active)?;
            }
        }
        codex_tmp::seed_tmp(&active, true)?;
        fs::write(active.join(API_MEMO), b"updated memo")?;
        fs::write(active.join("codex-home/auth.json"), b"updated")?;
        rollback(&root, &options).await?;
        assert_private(&source, managed, with_auth, b"updated", b"updated memo")?;
        if !with_auth {
            assert_eq!(fs::read(source.join(LOOKALIKE))?, b"retained");
        }
        writeln!(
            std::io::stdout(),
            "handback managed={managed} api_auth={with_auth}: retained bytes match, tmp roots carried={}, 1 rollback boot",
            usize::from(!managed)
        )?;
    }
    Ok(())
}

fn dual_fixture(executable: &Path, markers: &[u8]) -> Test<(Scratch, Options)> {
    let (root, options) = quickstart_fixture()?;
    native_fixture::make_native_with(&root, markers)?;
    seed_device(&root, executable)?;
    seed_fork(&root, 1_022_200)?;
    let private = root.0.join(FORK).join("private");
    codex_tmp::seed_tmp(&private, true)?;
    write(&private.join("codex-home/auth.json"), AUTH)?;
    write(&private.join("screen-pairing.txt"), PAIRING)?;
    write(&private.join(PRIMARY_MARKER), b"")?;
    Ok((root, options))
}

async fn install_api_mode(root: &Scratch, options: &mut Options) -> Test {
    let _service = ready(root)?;
    let api_config = |config: &str| config.replace("mode = \"chatgpt\"", "mode = \"api_key\"");
    let config = api_config(CONFIG);
    write(&root.0.join(FORK).join("private/bridge.toml"), config.as_bytes())?;
    let projection = root.0.join("setup-config");
    fs::write(&projection, api_config(&fs::read_to_string(&projection)?))?;
    codex_tmp::assert_frame(
        &codex_tmp::probe(&root.0, &["a2"])?,
        1_022_200,
        93 + config.len() as u64,
        [true, true],
    )?;
    write(
        &root.0.join("api-key-status-reply"),
        b"echo-install: api-key-status completed\n",
    )?;
    let server = serve_release(options, bundle_archive(root, None)?).await?;
    let actual = install_with_policy(
        options,
        |_| unreachable!("the synthetic API-key account and Port OS are ready"),
        || Err(Failure("legacy_wake")),
        |_| Ok(()),
        &crate::Cancellation::default(),
        async { policy::tests::fixture(true, true) },
    )
    .await;
    server.await??;
    assert_eq!(
        actual,
        Ok("0.2.0".into()),
        "{:?}",
        fs::read_to_string(root.0.join("transaction-error"))
    );
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    assert_eq!(ledger.matches("--host api-key-status").count(), 1);
    assert!(!ledger.contains("--host ensure-signin"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_retains_unmanaged_api_tmp_after_mode_normalization() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    let (root, mut options) = dual_fixture(&executable, &markers)?;
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    codex_tmp::seed_api_home(&source, false, false)?;
    fs::set_permissions(source.join(API_HOME), fs::Permissions::from_mode(0o755))?;
    install(&root, &mut options).await?;
    assert_eq!(fs::metadata(active.join(API_HOME))?.permissions().mode() & 0o777, 0o700);
    codex_tmp::assert_scratch(&active.join(API_TMP), false)?;
    options.command = "rollback".into();
    rollback(&root, &options).await?;
    codex_tmp::assert_api_state(&source, b"memo", false)?;
    codex_tmp::assert_scratch(&source.join(API_TMP), false)?;
    writeln!(
        std::io::stdout(),
        "unmanaged sibling regular tmp bytes survived takeover and handback after mode normalization"
    )?;
    Ok(())
}

fn assert_active_copy(root: &Scratch, source: &Path, active: &Path, with_auth: bool, managed: bool) -> Test {
    for private in [source, active] {
        assert_primary(private, AUTH)?;
        if !with_auth {
            assert_eq!(fs::read(private.join(LOOKALIKE))?, b"retained");
        }
    }
    assert_api(source, managed, with_auth, b"memo")?;
    assert_private(active, managed, with_auth, AUTH, b"memo")?;
    codex_tmp::assert_scratch(&source.join(TMP), true)?;
    codex_tmp::assert_scratch(&source.join(API_TMP), managed)?;
    let ledger = fs::read_to_string(root.0.join("ledger"))?;
    let probe = ledger
        .find("--device install-capacity a2")
        .ok_or("capacity request missing")?;
    assert!(
        probe
            < ledger
                .find("--host-stage --no-reboot")
                .ok_or("native staging missing")?
    );
    assert_eq!(ledger.matches("--device install-capacity a2").count(), 1);
    assert!(!ledger.contains("strict-"));
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    writeln!(
        std::io::stdout(),
        "takeover managed={managed} api_auth={with_auth}: 1 capacity request, 1 boot, retained bytes match, tmp roots carried={}, both source scratch trees preserved",
        usize::from(!managed)
    )?;
    Ok(())
}

fn assert_primary(private: &Path, auth: &[u8]) -> Test {
    assert_eq!(fs::read(private.join("codex-home/auth.json"))?, auth);
    assert_eq!(fs::read(private.join("screen-pairing.txt"))?, PAIRING);
    assert_eq!(fs::read(private.join(PRIMARY_MARKER))?, b"");
    Ok(())
}

fn assert_api(private: &Path, managed: bool, with_auth: bool, memo: &[u8]) -> Test {
    if managed {
        codex_tmp::assert_api_state(private, memo, with_auth)?;
    } else {
        assert_absent(&private.join(API_MARKER));
        assert_absent(&private.join(codex_tmp::API_AUTH));
        assert_eq!(fs::read(private.join(API_MEMO))?, memo);
    }
    Ok(())
}

fn assert_private(private: &Path, managed: bool, with_auth: bool, auth: &[u8], memo: &[u8]) -> Test {
    assert_primary(private, auth)?;
    assert_api(private, managed, with_auth, memo)?;
    assert_absent(&private.join(TMP));
    if managed {
        assert_absent(&private.join(API_TMP));
    } else {
        codex_tmp::assert_scratch(&private.join(API_TMP), false)?;
    }
    Ok(())
}

async fn assert_dual_refusals(root: &Scratch, options: &Options, source: &Path, active: &Path) -> Test {
    let memo = source.join(API_MEMO);
    fs::write(&memo, b"changed fork memo")?;
    refuse_handback(
        root,
        options,
        b"legacy private or home data diverged; fork rollback refused",
    )
    .await?;
    assert_eq!(fs::read(&memo)?, b"changed fork memo");
    fs::write(&memo, b"memo")?;
    let target = root.0.join("handback-link-target");
    fs::write(&target, b"retained target")?;
    for fault in [API_HOME, API_TMP, API_MEMO] {
        let link = active.join(fault);
        let spare = root.0.join("displaced");
        let moved = link.exists();
        if moved {
            fs::rename(&link, &spare)?;
        }
        symlink(&target, &link)?;
        refuse_handback(root, options, b"open install file").await?;
        assert_eq!(fs::read_link(&link)?, target);
        assert_eq!(fs::read(&target)?, b"retained target");
        assert_primary(source, AUTH)?;
        codex_tmp::assert_api_state(source, b"memo", true)?;
        fs::remove_file(link.clone())?;
        if moved {
            fs::rename(spare, &link)?;
        }
        writeln!(
            std::io::stdout(),
            "active {fault}: original publication, link and target unchanged"
        )?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires the prebuilt Linux echo-bridge transaction test executable"]
async fn t3_c1_install_native_transaction_preserves_historical_primary_preimage() -> Test {
    let executable = driver()?;
    let markers = candidate_markers(&executable, &CAPABILITIES)?;
    let (root, mut options) = dual_fixture(&executable, &markers)?;
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    codex_tmp::seed_api_home(&source, false, false)?;
    let scratch = source.join(API_TMP).join(SCRATCH_BIN);
    for path in [
        source.join("codex-home/auth.json"),
        source.join("screen-pairing.txt"),
        source.join(PRIMARY_MARKER),
        source.join(API_MARKER),
        source.join(API_MEMO),
        scratch.clone(),
    ] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    install(&root, &mut options).await?;
    write(
        &root.0.join(A2).join("bin/.install/fork-data"),
        b"b747aeb1277500666d74b22072c1c2d476a74f5d3002b283145eb23041cafcbc\n\
          e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
    )?;
    options.command = "rollback".into();
    fs::write(&scratch, b"changed scratch")?;
    refuse_handback(
        &root,
        &options,
        b"legacy private or home data diverged; fork rollback refused",
    )
    .await?;
    fs::write(&scratch, b"elevenbytes")?;
    codex_tmp::seed_tmp(&active, true)?;
    codex_tmp::seed_api_home(&active, true, false)?;
    rollback(&root, &options).await?;
    assert_private(&source, true, false, AUTH, b"memo")?;
    writeln!(
        std::io::stdout(),
        "historical primary-only receipt: sibling scratch divergence refused, restored receipt handed back both homes, 0 tmp roots"
    )?;
    Ok(())
}

async fn rollback(root: &Scratch, options: &Options) -> Test {
    let transaction_error = root.0.join("transaction-error");
    if transaction_error.is_file() {
        fs::remove_file(&transaction_error)?;
    }
    assert_eq!(
        crate::lifecycle::execute(options).await,
        Ok(serde_json::json!({"type":"result", "command":"rollback", "ok":true})),
        "{:?}",
        fs::read_to_string(transaction_error)
    );
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"2");
    Ok(())
}

fn seed_historical_preimage(root: &Scratch, source: &Path, scratch: &Path) -> Test {
    // Preimage from the original full-tree digest for these three files
    // with mode 0600 and an empty fork home directory.
    for file in [
        source.join("codex-home/auth.json"),
        source.join("screen-pairing.txt"),
        scratch.to_path_buf(),
    ] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600))?;
    }
    fs::write(
        root.0.join(A2).join("bin/.install/fork-data"),
        concat!(
            "995c3eed5b7b33f6ea6951c8ddd987adc9605c650d079afc2a4530e0d159906b\n",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
        ),
    )?;
    Ok(())
}

async fn refuse_handback(root: &Scratch, options: &Options, reason: &[u8]) -> Test {
    assert_eq!(
        crate::lifecycle::execute(options).await,
        Err(Failure("rollback_failed"))
    );
    assert_eq!(fs::read(root.0.join("transaction-error"))?, reason);
    assert_eq!(fs::read(root.0.join("boot-count"))?, b"1");
    writeln!(
        std::io::stdout(),
        "handback refusal: {}, 0 rollback reboots",
        std::str::from_utf8(reason)?
    )?;
    Ok(())
}
