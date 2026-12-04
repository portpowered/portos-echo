//! T3: an idle configured bridge stays cheap with screen packs installed.
use super::*;

const IDLE_PACKS: usize = 4;
const IDLE_PACK_BYTES: usize = 4 * 1024 * 1024;
const IDLE_SETTLE: Duration = Duration::from_secs(5);
const IDLE_WINDOW: Duration = Duration::from_secs(15);
/// 5% of one core over the window, in clock ticks.
const IDLE_BUDGET_TICKS: u64 = 75;

/// CPU clock ticks (1/100 s on Linux) the process has used, user plus system.
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    // The command name may hold spaces; the numeric fields follow its closing parenthesis.
    let fields: Vec<&str> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
    fields[11].parse::<u64>().unwrap() + fields[12].parse::<u64>().unwrap()
}

fn install_idle_packs(home: &Path) {
    for index in 0..IDLE_PACKS {
        let pack = home.join(format!("screens/template@1.0.{index}"));
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = json!({"format":1,"name":"template","version":format!("1.0.{index}"),
            "character":{"rest":"rest.png"}});
        std::fs::write(pack.join("pack.json"), manifest.to_string()).unwrap();
        std::fs::write(
            pack.join("rest.png"),
            vec![u8::try_from(index).unwrap(); IDLE_PACK_BYTES],
        )
        .unwrap();
    }
}

/// Answer the owner's idle describe probes so the window measures idle, not recovery.
async fn answer_probes(mut satellite: tokio::net::TcpStream) {
    while let Ok(Some((header, _))) = bridge_short::frame(&mut satellite).await {
        if header["type"] == "describe" {
            bridge_short::send(&mut satellite, "info", json!({"satellite":{"name":"synthetic"}})).await;
        }
    }
}

// The pack watcher once read and hashed every installed pack four times a second, which held one core at 100% on
// the Echo. The legacy-owner version of this check measured 22 ticks healthy and 1037 ticks before the fix over the
// same 15 s window (debug build). The budget is 75 ticks (5% of a core).
#[tokio::test]
#[ignore = "T3 requires a prebuilt embedded echo-bridge"]
async fn t3_embedded_voice_idle_with_installed_screen_packs_stays_under_cpu_budget() {
    let fixture = EmbeddedVoice::new(echo_config::LiveMode::Chatgpt).await;
    configured::add_binary_home(fixture.root());
    install_idle_packs(&fixture.root().join("agent-home"));
    let mut process = Process::spawn(&mut fixture.command());
    let satellite = admitted(&fixture, &mut process).await;
    let probes = tokio::spawn(answer_probes(satellite));
    let pid = process.child.id().unwrap();

    tokio::time::sleep(IDLE_SETTLE).await;
    let before = cpu_ticks(pid);
    tokio::time::sleep(IDLE_WINDOW).await;
    let used = cpu_ticks(pid) - before;
    writeln!(
        std::io::stdout(),
        "idle configured bridge cpu: {used} ticks in {} s (budget {IDLE_BUDGET_TICKS})",
        IDLE_WINDOW.as_secs()
    )
    .unwrap();

    // The budget only means something if the bridge was watching these packs.
    let address = screen_address(&fixture.root().join("trace"), 0).await.to_string();
    for index in 0..IDLE_PACKS {
        let file = format!("/screen-packs/v1/template@1.0.{index}/pack.json?token=synthetic-screen-pair");
        let served = health(&address, "GET", &file).await;
        assert!(
            served.starts_with("HTTP/1.1 200 OK\r\n"),
            "pack {index} is not installed"
        );
    }
    assert!(
        used < IDLE_BUDGET_TICKS,
        "idle configured bridge used {used} CPU ticks in {} s; budget {IDLE_BUDGET_TICKS}",
        IDLE_WINDOW.as_secs()
    );
    probes.abort();
    completed(&mut process, 0, "").await;
    fixture.assert_released();
}
