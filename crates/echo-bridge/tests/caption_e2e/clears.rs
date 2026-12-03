//! Mute and the run's end each clear the strip; what is said while the
//! screen is muted never shows.
use super::*;
use std::sync::OnceLock;

const BEFORE: &str = "Shown before mute.";
const HIDDEN: &str = "Hidden-while-muted words. ";
const AFTER: &str = "Shown after mute.";
/// Longer than the call: only mute and the run's end may clear.
const LINGER_MS: u32 = 60_000;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_mute_and_run_end_each_clear() {
    within(Box::pin(clears())).await;
}

/// A sentence, the screen muted for the next, then unmuted for the last.
async fn muted_reply(script: Script, page: &Page, screen: &VoiceScreen, muted: &OnceLock<Instant>) {
    script.said("user", reply::USER, true).await;
    script.said("assistant", &format!("{BEFORE} "), false).await;
    script.paced(10, 3000).await;
    page.until(|caption| caption.text == BEFORE && caption.done).await;
    muted.set(Instant::now()).unwrap();
    screen.mute(true).unwrap();
    script.said("assistant", HIDDEN, false).await;
    script.paced(10, 3000).await;
    screen.mute(false).unwrap();
    script.said("assistant", AFTER, false).await;
    script.paced(10, 3000).await;
    script.done(&format!("{BEFORE} {HIDDEN}{AFTER}")).await;
}

async fn clears() {
    let stage = Stage::open(Settings {
        captions: true,
        linger_ms: LINGER_MS,
    })
    .await;
    let page = stage.page(true).await;
    let muted = OnceLock::new();
    let (shared, screen, at) = (&page, &stage.screen, &muted);
    let wire = Box::pin(stage.call(|script| muted_reply(script, shared, screen, at))).await;
    page.cleared(2).await;
    let captions = page.captions();
    let shown: Vec<_> = captions
        .iter()
        .map(|caption| (caption.line, caption.text.as_str(), caption.done))
        .collect();
    // What was said while muted never shows; the line it took is skipped.
    assert_eq!(
        shown,
        [
            (Some(0), BEFORE, true),
            (None, "", true),
            (Some(2), AFTER, false),
            (Some(2), AFTER, true),
            (None, "", true),
        ]
    );
    assert!(!page.holds("Hidden-while-muted"));
    // 4. Mute clears at once; the run's end clears what the linger would
    // have kept, after the listen window.
    let after = ms(*muted.get().unwrap(), captions[1].arrived);
    let ended = ms(echo::last_audible_at(&wire), captions[4].arrived);
    writeln!(
        std::io::stdout(),
        "CAPTIONS clears: mute_cleared_after_ms={after} end_cleared_after_last_chunk_ms={ended}"
    )
    .unwrap();
    assert!(
        (0..=CLEAR_ALLOWANCE_MS).contains(&after),
        "mute cleared {after} ms after"
    );
    assert!(ended >= 800, "{ended} ms");
    page.stop();
    let mut words = reply::words();
    words.extend(["Hidden-while-muted", "Shown before", "Shown after"]);
    let rows = replies(&stage.finish(&words).await);
    assert_eq!(rows.len(), 1, "one row per reply");
    row_is(&rows[0], 3, 4, 0, &["mute", "end"]);
}
