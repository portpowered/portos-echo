//! A page that stops reading: captions it cannot take are dropped and
//! counted, and every screen frame still arrives in order. The transcript
//! runs minutes ahead of its audio: events past the strip's queue cap are
//! skipped and counted.
use super::*;
use echo_screen_contract::UiState;

const BATCHES: usize = 100;
/// Few enough that pieces waiting for their audio stay under the strip's cap.
const PER_BATCH: usize = 25;
/// Screen frames published while the page is stalled, besides the last.
const STATES: usize = 10;

fn flood_line(number: usize) -> String {
    format!("Flood line {number} {}. ", "synthetic ".repeat(36).trim_end())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_full_queue_drops_captions_never_frames() {
    within(Box::pin(full())).await;
}

/// Many long sentences, a little audio after each batch, and screen frames
/// published while the page is stalled.
async fn flood(script: Script, screen: &VoiceScreen) {
    script.said("user", reply::USER, true).await;
    for batch in 0..BATCHES {
        for line in 0..PER_BATCH {
            let text = flood_line(batch * PER_BATCH + line);
            script.said("assistant", &text, false).await;
        }
        script.paced(2, 3000).await;
        if batch < STATES {
            let face = [UiState::Thinking, UiState::Speaking][batch % 2].clone();
            screen.publish(face).unwrap();
        }
    }
    script.done("Flood done.").await;
}

async fn full() {
    let stage = Stage::open(Settings::new(true, 700)).await;
    // The stalled page: a small receive buffer, asked for captions, never read.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut stalled = socket.connect(stage.address).await.unwrap();
    page::ask(&mut stalled, true).await;
    // A page that keeps reading, beside it.
    let browser = Browser::open(stage.address).await;
    let screen = &stage.screen;
    Box::pin(stage.call(|script| flood(script, screen))).await;
    browser.emptied(1).await;
    let shown = browser.shown();
    browser.close().await;
    browser::bounded(&shown, &["Ultraviolet"]);
    let flooded = shown.iter().filter(|change| !change.lines.is_empty()).count();
    writeln!(
        std::io::stdout(),
        "CAPTIONS page full queue: changes={} shown={flooded}",
        shown.len()
    )
    .unwrap();
    assert!(flooded > 0 && shown.last().unwrap().lines.is_empty());
    let last = UiState::Ready {
        message: "synthetic end".into(),
    };
    stage.screen.publish(last.clone()).unwrap();
    // The page reads again.
    let mut reader = BufReader::new(stalled);
    page::head(&mut reader).await;
    let page = Page::read(reader);
    while page.frames().last().is_none_or(|frame| frame.state != last) {
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let (frames, captions) = (page.frames(), page.captions());
    page.stop();
    // 7. Every frame arrived, in order, with no gap in its sequence.
    let gapless = frames.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1);
    let published = frames
        .iter()
        .filter(|frame| matches!(frame.state, UiState::Thinking | UiState::Speaking))
        .count();
    assert_eq!((gapless, published), (true, STATES), "frames in sequence");
    let words = ["Flood line", "synthetic synthetic", "Ultraviolet"];
    let rows = replies(&stage.finish(&words).await);
    assert_eq!(rows.len(), 1, "one row per reply");
    counted(&rows[0], captions.len(), frames.len());
}

/// The row has the reply's counts. Its `dropped` counts captions no screen
/// took; the page reading beside the stalled one takes most of them, so how
/// many is a matter of scheduling and only its bound is checked. Each event
/// shows for its reading time: most of the flood is past the queue cap.
/// The voice loop never waits for the caption task: a piece it cannot hand
/// over is counted in `dropped`, not in `pieces`, so every piece is in one
/// of the two.
fn counted(row: &Value, read: usize, frames: usize) {
    let total = u64::try_from(BATCHES * PER_BATCH).unwrap();
    let dropped = row["dropped"].as_u64().unwrap();
    writeln!(
        std::io::stdout(),
        "CAPTIONS full queue: lines={} skipped={} caption_events_read={read} dropped={dropped} frames={frames} row={row}",
        row["lines"], row["skipped"],
    )
    .unwrap();
    assert!(read < BATCHES * PER_BATCH && dropped <= total);
    let (lines, skipped) = (row["lines"].as_u64().unwrap(), row["skipped"].as_u64().unwrap());
    assert!(lines > 0 && lines < total && skipped > 0, "{row}");
    let pieces = row["pieces"].as_u64().unwrap();
    assert!(pieces <= total + 1 && pieces + dropped >= total + 1, "{row}");
    let flags = (row["taken"].clone(), row["lang"].clone(), row["annotated"].clone());
    assert_eq!(flags, (json!(true), json!(["und"]), json!(0)));
}
