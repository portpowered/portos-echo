use super::*;

pub(super) async fn run(root: &Scratch, options: &mut Options, historical: bool) -> Test {
    let source = root.0.join(FORK).join("private");
    let active = root.0.join(A2).join("private");
    let scratch = source.join(ALIASES).join("codex-app-server");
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
    let transaction_error = root.0.join("transaction-error");
    fs::remove_file(&transaction_error)?;
    assert_eq!(
        crate::lifecycle::execute(options).await,
        Ok(serde_json::json!({"type":"result", "command":"rollback", "ok":true})),
        "{:?}",
        fs::read_to_string(transaction_error)
    );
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
