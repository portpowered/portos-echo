//! A barge-in cut: what shows stays through the flush until the answer's
//! first event replaces it, and no word whose audio the cut threw away ever
//! shows.
//!
//! The voice loop takes any assistant transcript after a cut as the next
//! reply and plays its audio, so captions show it too: they follow what is
//! heard. The script, like the device's, sends only audio of the cut reply
//! after the cut.
use super::*;

const OLD: i16 = 3000;
const NEW: i16 = 12000;
const FIRST: &str = "Zebra-cut story begins.";
const ANSWER: &str = "Fresh answer.";

/// A long reply the user talks over, late pieces of it, then the answer.
async fn barged(script: Script) {
    script.said("user", reply::USER, true).await;
    script.said("assistant", FIRST, false).await;
    script.burst(60, OLD).await;
    script.paced(30, OLD).await;
    // Text whose audio is still queued when the user talks over it.
    script.said("assistant", " Never-shown queued words. ", false).await;
    script.said("user", "wait", false).await;
    script.until("hassmic-flush").await;
    // The model talks on for a while: late audio of the cut reply.
    // Within the listen window, which late audio of a cut reply does not renew.
    script.paced(20, OLD).await;
    script.said("user", "wait, stop", true).await;
    script.paced(5, OLD).await;
    script.said("assistant", ANSWER, false).await;
    script.paced(5, NEW).await;
    script.done(ANSWER).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_cut_keeps_what_shows_and_nothing_past_it_shows() {
    within(Box::pin(cut())).await;
}

async fn cut() {
    let stage = Stage::open(Settings::new(true, 700)).await;
    let page = stage.page(true).await;
    let browser = Browser::open(stage.address).await;
    let after_stop = async {
        browser.until(|shown| shown.lines == [ANSWER]).await;
        browser.shot("cut-answer").await;
    };
    let (wire, ()) = tokio::join!(Box::pin(stage.call(barged)), after_stop);
    page.cleared(2).await;
    browser.emptied(1).await;
    on_the_page(&browser.shown(), &wire);
    browser.close().await;
    let captions = page.captions();
    // The first sentence, whose audio played; the answer in its place; the
    // call's end. Nothing whose audio was cut ever shows.
    assert_eq!(
        settled(&captions),
        [
            (Some(0), FIRST, true),
            (None, "", true),
            (Some(1), ANSWER, true),
            (None, "", true),
        ]
    );
    assert!(!page.holds("Never-shown") && !page.holds("Ultraviolet"));
    // 3. The cut clears nothing: the first clear replaces the first sentence
    // with the answer, after the flush.
    let flush = echo::arrived(&wire, "hassmic-flush").unwrap();
    let clear = captions.iter().find(|caption| caption.line.is_none()).unwrap();
    let after = ms(flush, clear.arrived);
    writeln!(std::io::stdout(), "CAPTIONS cut: replaced_after_flush_ms={after}").unwrap();
    assert!(after > CLEAR_ALLOWANCE_MS, "{after} ms");
    page.stop();
    let rows = replies(&stage.finish(&reply::words()).await);
    writeln!(std::io::stdout(), "CAPTIONS cut rows: {}", json!(rows)).unwrap();
    assert_eq!(rows.len(), 2, "one row per reply");
    row_is(&rows[0], 1, 2, 0, &[]);
    let ended = rows[1]["cleared"] == json!(["end"]);
    row_is(&rows[1], 1, 2, 0, if ended { &["end"][..] } else { &[][..] });
}

/// The events as the stream carried them: each line is sent once, whole.
fn settled(captions: &[page::Caption]) -> Vec<(Option<u64>, &str, bool)> {
    captions
        .iter()
        .map(|caption| (caption.line, caption.text.as_str(), caption.done))
        .collect()
}

/// Item 3 on the page's DOM: the first sentence, kept through the flush,
/// then the answer in its place.
fn on_the_page(shown: &[browser::Shown], wire: &Wire) {
    browser::bounded(shown, &["Never-shown", "Ultraviolet"]);
    let steady = browser::steady(shown);
    let texts: Vec<_> = steady.iter().map(|change| change.lines.join(" / ")).collect();
    assert_eq!(texts, [FIRST, ANSWER, ""], "what the page showed");
    let flush = echo::arrived(wire, "hassmic-flush").unwrap();
    let after = ms(flush, steady[1].at);
    writeln!(std::io::stdout(), "CAPTIONS page cut: replaced_after_flush_ms={after}").unwrap();
    assert!(
        after > CLEAR_ALLOWANCE_MS,
        "the page replaced it {after} ms from the flush"
    );
}
