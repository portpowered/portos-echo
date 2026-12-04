//! Repeated wakes retain one actual pinned call until idle or operator kill.
use super::*;
use std::io::Write;

#[derive(Clone, Copy)]
pub(super) enum Ending {
    Eof,
    Idle,
    Kill,
}

impl Ending {
    /// Only Idle needs the second wake on the held call. Kill would repeat that
    /// same second reply with the same checks before its own kill-only checks.
    pub(super) fn runs(self) -> usize {
        match self {
            Self::Eof | Self::Kill => 1,
            Self::Idle => 2,
        }
    }
}

#[tokio::test]
async fn t3_pinned_voice_reuses_one_call_for_two_played_replies_then_expires() {
    tokio::time::timeout(Duration::from_secs(25), Box::pin(exercise(Ending::Idle)))
        .await
        .unwrap();
}

#[tokio::test]
async fn t3_pinned_voice_operator_kill_stops_held_call_before_eof() {
    tokio::time::timeout(Duration::from_secs(25), Box::pin(exercise(Ending::Kill)))
        .await
        .unwrap();
}

pub(super) async fn replies(
    root: &Path,
    runs: usize,
    satellite: &mut TcpStream,
    input: &mut tokio::process::ChildStdin,
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    commands: &mpsc::Sender<RemoteCommand>,
    clock: &mut mpsc::Receiver<()>,
) {
    for run in 1..=runs {
        commands.send(RemoteCommand::Begin).await.unwrap();
        if run > 1 {
            wake(satellite).await;
        }
        capture(satellite, input, output).await;
        playback(root, satellite, commands, input, output, clock).await;
        settle(root, satellite, input, output, clock, (run, run)).await;
    }
}

pub(super) async fn finish(
    root: &Path,
    ending: Ending,
    input: &mut tokio::process::ChildStdin,
    output: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
) {
    assert_eq!(count(root, "live.closed"), 0);
    let milliseconds = match ending {
        Ending::Eof => return,
        Ending::Idle => 120_000,
        Ending::Kill => {
            let result = Command::new(env!("CARGO_BIN_EXE_echo-bridge"))
                .current_dir(root)
                .args(["kill", "--config", "bridge.toml"])
                .output()
                .await
                .unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            assert_eq!(result.stderr, b"");
            20
        }
    };
    input
        .write_all(format!("{}\n", json!({"action":"advance_clock", "milliseconds":milliseconds})).as_bytes())
        .await
        .unwrap();
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        observed,
        json!({"event":"bridge.clock_advanced","milliseconds":milliseconds})
    );
    let observed: Value = serde_json::from_str(&output.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(observed, json!({"event":"bridge.ready"}));
    closed(root, ending);
}

pub(super) fn closed(root: &Path, ending: Ending) {
    let rows: Vec<Value> = std::fs::read_to_string(root.join("trace"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let closes: Vec<_> = rows.iter().filter(|row| row["event"] == "live.closed").collect();
    assert_eq!(closes.len(), 1);
    assert_eq!(
        closes[0]["reason"],
        match ending {
            Ending::Eof => "shutdown",
            Ending::Idle => "idle",
            Ending::Kill => "kill",
        }
    );
    assert_eq!(count(root, "kill.enabled"), usize::from(matches!(ending, Ending::Kill)));
    assert_eq!(count(root, "bridge.run_completed"), ending.runs());
}

type Screen = tokio::io::Lines<BufReader<TcpStream>>;

pub(super) async fn collected(process: tokio::process::Child, root: &Path, ending: Ending, screen: &mut Screen) {
    let result = process.wait_with_output().await.unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    assert_eq!(result.stderr, b"");
    assert_eq!(result.stdout, b"");
    assert_eq!(next_frame(screen).await, None);
    closed(root, ending);
    assert_eq!(count(root, "bridge.error"), 0);
}

pub(in super::super) async fn screen(root: &Path) -> Screen {
    let mut stream = TcpStream::connect(screen_address(root)).await.unwrap();
    stream
        .write_all(b"GET /events?token=synthetic-screen-pair HTTP/1.1\r\nHost: local\r\n\r\n")
        .await
        .unwrap();
    let mut lines = BufReader::new(stream).lines();
    assert_eq!(lines.next_line().await.unwrap().unwrap(), "HTTP/1.1 200 OK");
    lines
}

pub(super) fn screen_address(root: &Path) -> std::net::SocketAddr {
    let rows: Vec<Value> = std::fs::read_to_string(root.join("trace"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    rows.iter().rfind(|row| row["event"] == "screen.listening").unwrap()["address"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

pub(in super::super) async fn next_frame(screen: &mut Screen) -> Option<Value> {
    while let Some(line) = screen.next_line().await.unwrap() {
        if let Some(data) = line.strip_prefix("data: ") {
            let frame: echo_screen_contract::ScreenFrame = serde_json::from_str(data).unwrap();
            return Some(serde_json::to_value(frame).unwrap());
        }
    }
    None
}

pub(super) async fn presentation(screen: &mut Screen, ending: Ending) {
    let ready = json!({"state":"ready","message":"Echo Live ready"});
    let mut expected = vec![
        ready.clone(),
        json!({"state":"listening"}),
        json!({"state":"connected"}),
        json!({"state":"speaking"}),
        json!({"state":"connected"}),
        ready.clone(),
    ];
    if ending.runs() == 2 {
        expected.extend([
            json!({"state":"listening"}),
            json!({"state":"speaking"}),
            json!({"state":"connected"}),
            ready.clone(),
        ]);
    }
    match ending {
        Ending::Eof => (),
        Ending::Idle => expected.push(ready),
        Ending::Kill => {
            let killed = json!({"state":"error", "relink":false,
                "message":"Kill switch enabled. Run echo-bridge kill --clear with your config."});
            expected.extend([killed.clone(), killed]);
        }
    }
    for (index, state) in expected.iter().enumerate() {
        assert_eq!(next_frame(screen).await, Some(json!({"seq":index + 1,"state":state})));
    }
}

// One sequence per call, including two-wake reuse, idle expiry and operator kill.
pub(super) fn setup_stages(rows: &[Value]) {
    let expected = [
        "call.peer_created",
        "call.offer_ready",
        "call.realtime_start_sent",
        "call.answer_received",
        "call.answer_applied",
        "call.ice_connected",
        "call.data_channel_open",
        "call.live_connected",
    ];
    let stages: Vec<_> = rows
        .iter()
        .filter(|row| expected.contains(&row["event"].as_str().unwrap()))
        .collect();
    assert_eq!(
        stages
            .iter()
            .map(|row| row["event"].as_str().unwrap())
            .collect::<Vec<_>>(),
        expected
    );
    let wake = rows.iter().find(|row| row["event"] == "wyoming.run_started").unwrap()["elapsed_ms"]
        .as_u64()
        .unwrap();
    let mut previous = wake;
    for row in stages {
        let current = row["elapsed_ms"].as_u64().unwrap();
        assert!(current >= previous);
        let event = row["event"].as_str().unwrap();
        let mut expected = json!({"elapsed_ms": current, "event": event, "provider_auth_mode": "api_key"});
        if event == "call.realtime_start_sent" {
            expected["voice_source"] = json!("account");
        }
        assert_eq!(row, &expected);
        writeln!(
            std::io::stdout(),
            "setup_stage={event} elapsed_ms={current} delta_ms={}",
            current - previous
        )
        .unwrap();
        previous = current;
    }
}
