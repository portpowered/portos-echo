//! Mute and the call's end each clear the strip, and nothing else does;
//! what is said while the screen is muted never shows.
use super::*;
use std::sync::OnceLock;

const BEFORE: &str = "Shown before mute.";
const HIDDEN: &str = "Hidden-while-muted words. ";
const AFTER: &str = "Shown after mute.";
/// How long the last event stays after the call ends.
const LINGER_MS: u32 = 700;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_mute_and_run_end_each_clear() {
    within(Box::pin(clears())).await;
}

/// A sentence, the screen muted for the next once the page shows the first,
/// then unmuted for the last.
async fn muted_reply(script: Script, seen: (&Page, &Browser), screen: &VoiceScreen, muted: &OnceLock<Instant>) {
    let (page, browser) = seen;
    script.said("user", reply::USER, true).await;
    script.said("assistant", &format!("{BEFORE} "), false).await;
    script.paced(10, 3000).await;
    page.until(|caption| caption.text == BEFORE && caption.done).await;
    // Mute drops what waits for its sound, so it comes once the page shows it.
    browser.until(|shown| shown.lines == [BEFORE]).await;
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
    let stage = Stage::open(Settings::new(true, LINGER_MS)).await;
    let page = stage.page(true).await;
    let browser = Browser::open(stage.address).await;
    let muted = OnceLock::new();
    let (seen, screen, at) = ((&page, &browser), &stage.screen, &muted);
    let wire = Box::pin(stage.call(|script| muted_reply(script, seen, screen, at))).await;
    page.cleared(2).await;
    browser.emptied(2).await;
    let on_page = browser.shown();
    browser.close().await;
    let captions = page.captions();
    let shown: Vec<_> = captions
        .iter()
        .map(|caption| (caption.line, caption.text.as_str(), caption.done))
        .collect();
    // What was said while muted never shows. The sentence after it shows
    // whole once its audio is all handed: its audio is shorter than the
    // speaking rate puts it.
    assert_eq!(
        shown,
        [
            (Some(0), BEFORE, true),
            (None, "", true),
            (Some(1), AFTER, true),
            (None, "", true),
        ]
    );
    assert!(!page.holds("Hidden-while-muted"));
    // 4. Mute clears at once; the call's end, after the listen window, clears
    // the last event a linger later.
    let after = ms(*muted.get().unwrap(), captions[1].arrived);
    let ended = ms(echo::last_audible_at(&wire), captions[3].arrived);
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
    // After the bridge's own clear is judged, so a late clear names the bridge.
    on_the_page(&on_page, *muted.get().unwrap(), &wire);
    page.stop();
    let mut words = reply::words();
    words.extend(["Hidden-while-muted", "Shown before", "Shown after"]);
    let rows = replies(&stage.finish(&words).await);
    assert_eq!(rows.len(), 1, "one row per reply");
    // The call may end before or after the last event is read and the row closes.
    let ended = rows[0]["cleared"] == json!(["mute", "end"]);
    row_is(
        &rows[0],
        2,
        4,
        0,
        if ended { &["mute", "end"][..] } else { &["mute"][..] },
    );
}

/// Item 4 on the page's DOM: mute empties the strip at once, the run's end
/// empties it again, and nothing said while muted shows.
fn on_the_page(shown: &[browser::Shown], muted: Instant, wire: &Wire) {
    browser::bounded(shown, &["Hidden-while-muted", "Ultraviolet"]);
    let texts: Vec<_> = browser::steady(shown)
        .iter()
        .map(|change| change.lines.join(" / "))
        .collect();
    assert_eq!(texts, [BEFORE, "", AFTER, ""], "what the page showed");
    let after = ms(muted, shown[1].at);
    let ended = ms(echo::last_audible_at(wire), shown[3].at);
    writeln!(
        std::io::stdout(),
        "CAPTIONS page clears: mute_cleared_after_ms={after} end_cleared_after_last_chunk_ms={ended}"
    )
    .unwrap();
    // The bridge's clear is held to CLEAR_ALLOWANCE_MS on the page protocol
    // (`clears`). How soon headless Chromium paints it is runner timing, so
    // the page is held to order: it empties no earlier than mute, and on its
    // own rather than only when the next line replaces it (`steady` keeps a
    // replaced emptying out of `texts`). The milliseconds are evidence; the
    // device judges paint latency at T5.
    assert!(after >= -CLOCK_ALLOWANCE_MS, "the page cleared {after} ms before mute");
    assert!(ended >= 800, "{ended} ms");
}
