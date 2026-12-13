//! T3 full-stack captions, `make e2e-captions` (design 2026-12-02-agent-captions,
//! section 7.1): the production voice loop over the real Wyoming client and a
//! loopback Echo, the runtime's screen server with its lip sync and captions,
//! a scripted Live model and paired event-stream observers. Every scripted
//! word is synthetic, and the trace is checked to hold none of them.
use super::*;
use echo_bridge::{
    bridge_runtime::VoiceScreen,
    bridge_trace::Trace,
    bridge_voice::{Options, run},
};
use echo_link::{EchoLink, LinkConnector, LinkEvent, LinkEvents};
use std::sync::{Arc, Mutex};
use tokio::{sync::mpsc, time::Instant};

mod browser;
mod clears;
mod cut;
mod echo;
mod full;
mod page;
mod readings;
mod reply;
mod script;

use browser::Browser;
use echo::Wire;
use page::Page;
use script::Script;

/// From a reply frame's hand-off to its sound, as `screen.mouth_delay_ms`.
const DELAY_MS: u64 = 150;
/// The two clocks a show time is read against: the stream's and the device's.
const CLOCK_ALLOWANCE_MS: i64 = 30;
/// `Options::reply_lead_ms`: how far ahead of play-out the Echo is handed audio.
const REPLY_LEAD_MS: u16 = 200;
/// How far a clear may land from where the design puts it.
const CLEAR_ALLOWANCE_MS: i64 = 250;

/// What a run's screen is configured with.
#[derive(Clone, Copy)]
struct Settings {
    captions: bool,
    linger_ms: u32,
    readings: echo_config::CaptionReadings,
}

impl Settings {
    /// Captions on or off with readings `auto`, the default.
    fn new(captions: bool, linger_ms: u32) -> Self {
        Self {
            captions,
            linger_ms,
            readings: echo_config::CaptionReadings::Auto,
        }
    }
}

/// The runtime's screen with its trace, for one or more calls.
struct Stage {
    screen: VoiceScreen,
    address: std::net::SocketAddr,
    directory: tempfile::TempDir,
}

impl Stage {
    async fn open(settings: Settings) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let token = directory.path().join("screen-pairing.txt");
        std::fs::write(&token, "synthetic-screen-pair\n").unwrap();
        let config = echo_config::ScreenConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            pairing_token_file: token,
            packs: Vec::new(),
            mouth_delay_ms: u16::try_from(DELAY_MS).unwrap(),
            captions: settings.captions,
            caption_readings: settings.readings,
            caption_linger_ms: settings.linger_ms,
            surface_idle_seconds: 300,
            clock: true,
            faces_from_transcript: true,
        };
        let trace = Trace::open(&directory.path().join("trace.jsonl"), "api_key").unwrap();
        let screen = VoiceScreen::bind(config, trace).await.unwrap();
        let address = screen.address().unwrap();
        Self {
            screen,
            address,
            directory,
        }
    }

    async fn page(&self, captions: bool) -> Page {
        Page::open(self.address, captions).await
    }

    /// One call from wake to the end of its idle window, with the model
    /// following `script`. Returns what the Echo was sent.
    async fn call<F: Future<Output = ()>>(&self, script: impl FnOnce(Script) -> F) -> Wire {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let wire = Wire::default();
        let hassmic = tokio::spawn(echo::device(listener, wire.clone()));
        let connector = echo_wyoming::adapter::connector(address, echo_wyoming::ClientOptions::default());
        let mut client = connector.connect().await.unwrap();
        let mut events = client.events().unwrap();
        client.enable_capture(30).await.unwrap();
        let Some(LinkEvent::Wake(microphone)) = events.recv().await.unwrap() else {
            unreachable!("the device wakes first")
        };
        // The runtime shows the face while the user talks.
        self.screen.publish(echo_screen_contract::UiState::Listening).unwrap();
        let (sender, receiver) = mpsc::channel(256);
        let mut port = bridge_barge::Model {
            events: receiver,
            retired: Arc::default(),
        };
        let options = Options {
            listen_timeout: Some(Duration::from_secs(1)),
            session_max: Duration::from_secs(600),
            reply_lead_ms: REPLY_LEAD_MS,
            response_deadline: Instant::now() + Duration::from_secs(10),
            played_timeout: Duration::from_secs(2),
            standalone_world: echo_bridge_world::bridge_world::Controller::new,
            muted: false,
        };
        let work = async {
            let result = run(
                &client,
                &mut events,
                microphone,
                &mut port,
                options,
                std::future::pending(),
                |_| Ok(()),
            )
            .await;
            drop(port);
            result
        };
        let held = sender.clone();
        let model = async move {
            script(Script::new(sender, wire.clone())).await;
            // Keep the call open while the run listens out its idle window.
            held.closed().await;
            wire
        };
        let (result, wire) = tokio::join!(self.screen.scope(work), model);
        result.unwrap();
        hassmic.await.unwrap();
        client.close().await.unwrap();
        wire
    }

    /// Stop the screen and read the trace back, checking that it holds none
    /// of `words`.
    async fn finish(self, words: &[&str]) -> Vec<Value> {
        self.screen.close().await.unwrap();
        let text = std::fs::read_to_string(self.directory.path().join("trace.jsonl")).unwrap();
        for word in words {
            assert!(!text.contains(word), "the trace holds a scripted word");
        }
        text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
    }
}

/// The `caption.reply` rows, without their envelope.
fn replies(rows: &[Value]) -> Vec<Value> {
    rows.iter()
        .filter(|row| row["event"] == "caption.reply")
        .map(|row| {
            let mut row = row.clone();
            let object = row.as_object_mut().unwrap();
            object.retain(|key, _| ROW_KEYS.contains(&key.as_str()));
            row
        })
        .collect()
}

const ROW_KEYS: [&str; 9] = [
    "lines",
    "pieces",
    "dropped",
    "skipped",
    "annotated",
    "lang",
    "lead_ms",
    "taken",
    "cleared",
];

/// A reply row's counts: lines, pieces, dropped, and what cleared it. No
/// event was passed over.
fn row_is(row: &Value, lines: u64, pieces: u64, dropped: u64, cleared: &[&str]) {
    let expected = json!({"lines": lines, "pieces": pieces, "dropped": dropped, "skipped": 0,
        "annotated": 0, "lang": ["und"], "taken": true, "cleared": cleared});
    let mut row = row.clone();
    row.as_object_mut().unwrap().remove("lead_ms");
    assert_eq!(row, expected);
}

/// Signed milliseconds from `from` to `to`.
fn ms(from: Instant, to: Instant) -> i64 {
    if to >= from {
        i64::try_from((to - from).as_millis()).unwrap()
    } else {
        -i64::try_from((from - to).as_millis()).unwrap()
    }
}

/// Run one scenario under the observation ceiling.
async fn within<F: Future<Output = ()>>(scenario: F) {
    tokio::time::timeout(OBSERVATION_TIMEOUT * 2, Box::pin(scenario))
        .await
        .unwrap();
}
