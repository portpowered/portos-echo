//! Built A2 update with a selected fake adb and an offline release.
use super::*;

#[tokio::test]
async fn t3_a2_update_fresh_wake_requires_playback_or_reports_call_failure() -> Result {
    use tokio::io::AsyncBufReadExt as _;
    for (json, broken) in [(false, false), (true, false), (false, true), (true, true)] {
        let fixture = retained()?;
        fs::write(fixture.0.join("update-response"), "parked 0.2.0\n")?;
        fs::write(
            fixture.0.join("trace-projection"),
            "wyoming.run_started\trun-1\t-\nend\n",
        )?;
        fs::write(fixture.0.join("prior-grant"), "synthetic linked grant")?;
        let barrier = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        fs::write(
            fixture.0.join("trace-barrier"),
            barrier.local_addr()?.port().to_string(),
        )?;
        let mut command = tokio::process::Command::from(fixture.command());
        command.arg("update");
        if json {
            command.arg("--json");
        }
        let mut child = command
            .args(["--adb", env!("CARGO_BIN_EXE_echo-setup-test-adb"), "--from-dir"])
            .arg(fixture.bundle()?)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().ok_or("missing stdout")?).lines();
        assert_update_instruction(&mut lines, json).await?;
        let mut poll = trace_poll(&barrier, &mut lines).await?;
        if !broken {
            release_poll(&mut poll).await?;
            poll = trace_poll(&barrier, &mut lines).await?;
        }
        let projection = if broken {
            "wyoming.run_started\trun-1\t-\ncall.start_failed\t-\t-\nreply.played\trun-1\tplayed\nend\n"
        } else {
            install_setup::PLAYED
        };
        fs::write(fixture.0.join("trace-projection"), projection)?;
        release_poll(&mut poll).await?;
        let terminal = lines.next_line().await?;
        assert_eq!(lines.next_line().await?, None);
        assert_update_result(terminal, child.wait_with_output().await?, json, broken)?;
        assert_update_retained(&fixture, if broken { 1 } else { 2 })?;
    }
    Ok(())
}

async fn assert_update_instruction(lines: &mut install_setup::CliLines, json: bool) -> Result {
    for message in [
        "Complete ChatGPT sign-in when the Echo shows it, then Port OS linking when required.",
        "Say Computer, pause, then ask a question near the Echo. Waiting for a played reply.",
    ] {
        let line = lines.next_line().await?.ok_or("missing update instruction")?;
        if json {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&line)?,
                serde_json::json!({
                    "type": "instruction", "message": message
                })
            );
        } else {
            assert_eq!(line, message);
        }
    }
    Ok(())
}

async fn trace_poll(
    barrier: &tokio::net::TcpListener,
    lines: &mut install_setup::CliLines,
) -> Result<tokio::net::TcpStream> {
    use tokio::io::AsyncReadExt as _;
    let (mut socket, _) = tokio::select! {
        line = lines.next_line() => return Err(format!("unexpected result before trace evidence: {:?}", line?).into()),
        observed = tokio::time::timeout(std::time::Duration::from_secs(10), barrier.accept()) => observed??,
    };
    let mut ready = [0; 5];
    socket.read_exact(&mut ready).await?;
    assert_eq!(&ready, b"ready");
    Ok(socket)
}

async fn release_poll(socket: &mut tokio::net::TcpStream) -> Result {
    use tokio::io::AsyncWriteExt as _;
    socket.write_all(&[1]).await?;
    Ok(())
}

fn assert_update_result(terminal: Option<String>, output: Output, json: bool, broken: bool) -> Result {
    const FIX: &str = "Call startup failed after the fresh wake (call.start_failed). Run doctor and retry setup.";
    assert_eq!(output.status.code(), Some(if broken { 3 } else { 0 }));
    if json {
        let result = serde_json::from_str::<serde_json::Value>(&terminal.ok_or("missing terminal result")?)?;
        let expected = if broken {
            serde_json::json!({"type":"result","command":"update","ok":false,"error":"setup_call_start_failed","fix":FIX})
        } else {
            serde_json::json!({"type":"result","command":"update","ok":true,"version":"0.2.0","setup":"complete"})
        };
        assert_eq!(result, expected);
        assert_eq!(output.stderr, b"");
    } else if broken {
        assert_eq!(terminal, None);
        assert_eq!(
            String::from_utf8(output.stderr)?,
            format!("echo-setup: setup_call_start_failed. {FIX}\n")
        );
    } else {
        assert_eq!(
            terminal.as_deref(),
            Some("Echo 0.2.0 installed, linked and confirmed a fresh wake and played reply.")
        );
        assert_eq!(output.stderr, b"");
    }
    Ok(())
}

fn assert_update_retained(fixture: &Fixture, polls: usize) -> Result {
    assert_eq!(fs::read_to_string(fixture.0.join("a2-installed"))?, "0.2.0\n");
    assert_eq!(
        fs::read_to_string(fixture.0.join("prior-grant"))?,
        "synthetic linked grant"
    );
    assert_eq!(fs::read_to_string(fixture.0.join("forwards.json"))?, "[]");
    let calls = fixture.ledger()?;
    let operations: Vec<_> = calls
        .iter()
        .filter_map(|argv| argv.last())
        .map(String::as_str)
        .collect();
    assert!(operations.iter().any(|op| op.contains("install --host update ")));
    assert!(
        operations
            .iter()
            .any(|op| op.starts_with("rm -rf '/data/local/echo-setup-"))
    );
    assert!(
        !operations
            .iter()
            .any(|op| op.contains("--host link") || op.contains("--host rollback"))
    );
    let trace_commands: Vec<_> = calls
        .iter()
        .filter(|argv| argv.get(3).is_some_and(|arg| arg.starts_with("sh -s -- /data/local")))
        .collect();
    let expected = format!("sh -s -- /data/local a2 '1:2:0:{}'", "a".repeat(64));
    assert_eq!(trace_commands.len(), polls);
    assert!(
        trace_commands
            .iter()
            .all(|argv| argv[..3] == ["-s", "SYNTHETIC-DEVICE", "shell"] && argv[3] == expected)
    );
    Ok(())
}
