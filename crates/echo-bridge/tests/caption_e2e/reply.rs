//! A whole reply: each sentence one event, shown whole with its audio in
//! place of the one before, the last kept through the reply's end and
//! cleared a linger after the call ends; the user's words and the stream
//! without captions stay clean.
use super::*;

/// The user's question. No screen and no trace may ever hold it.
pub(super) const USER: &str = "Ultraviolet-user-question-4 please";

/// Each sentence as the piece sent before its audio and the piece sent
/// eight frames into it, with that audio's level. Each is said over 2 s at
/// the speaker's pace, about the speaking rate the strip assumes, longer
/// than its reading time.
const SENTENCES: [(&str, &str, i16); 4] = [
    ("Synthetic caption one", " is here. ", 3000),
    ("Number two", " follows it. ", 9000),
    ("Three makes", " a pattern! ", 15000),
    ("Is four", " the last one?", 21000),
];

const LINGER_MS: u32 = 700;

fn whole() -> Vec<String> {
    SENTENCES
        .iter()
        .map(|(head, tail, _)| format!("{head}{tail}").trim().to_owned())
        .collect()
}

/// Where sentence `index`'s audio starts on the wire: half way up from the
/// level before it, so a chunk that mixes the two counts as the new one.
fn threshold(index: usize) -> u16 {
    let level = SENTENCES[index].2.unsigned_abs();
    let before = index
        .checked_sub(1)
        .map_or(0, |before| SENTENCES[before].2.unsigned_abs());
    before.midpoint(level).max(1)
}

/// The model answers in four sentences, each piece ahead of its audio.
pub(super) async fn answer(script: Script) {
    script.said("user", USER, true).await;
    for (head, tail, level) in SENTENCES {
        script.said("assistant", head, false).await;
        script.paced(8, level).await;
        script.said("assistant", tail, false).await;
        script.paced(92, level).await;
    }
    script.done(&whole().join(" ")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_reply_shows_sentences_with_their_audio_and_lingers() {
    within(Box::pin(reply())).await;
}

async fn reply() {
    let stage = Stage::open(Settings::new(true, LINGER_MS)).await;
    let page = stage.page(true).await;
    let plain = stage.page(false).await;
    let browser = Browser::open(stage.address).await;
    let (wire, ()) = tokio::join!(Box::pin(stage.call(answer)), mid_answer(&browser));
    // Each sentence after the first replaces the one before; the call's end
    // clears the last, a linger later.
    page.cleared(SENTENCES.len()).await;
    browser.emptied(1).await;
    browser.shot("reply-after").await;
    on_the_page(&browser.shown(), &wire);
    browser.close().await;
    on_the_stream(&page, &plain, &wire);
    page.stop();
    plain.stop();
    let rows = replies(&stage.finish(&words()).await);
    assert_eq!(rows.len(), 1, "one row per reply");
    let row = &rows[0];
    // Its row closed once the last sentence was read, before the call ended.
    row_is(row, 4, 9, 0, &[]);
    writeln!(std::io::stdout(), "CAPTIONS reply row: {row}").unwrap();
}

/// Items 1, 2, 4, 5 and 6 on the paired stream.
fn on_the_stream(page: &Page, plain: &Page, wire: &Wire) {
    let captions = page.captions();
    // 1. The text is the sentences, in order, each one whole event.
    assert_eq!(page::lines(&captions, 0), whole());
    let lines = captions.iter().filter(|caption| caption.line.is_some()).count();
    assert_eq!(lines, SENTENCES.len(), "each sentence is sent once, whole");
    // 2. No sentence shows before its audio is handed over and heard.
    shown_with_audio(&captions, wire);
    // 4. It stays through the reply's end; the call's end clears it.
    lingered(&captions, wire);
    assert!(captions.last().unwrap().line.is_none(), "nothing after the clear");
    // 5. The user's words reach no screen; 6. a stream that did not ask has no captions.
    assert!(!page.holds("Ultraviolet") && !plain.holds("Ultraviolet"));
    assert_eq!(plain.captions().len(), 0);
    assert_ne!(plain.frames().len(), 0);
}

/// The rubric's mid-answer screenshot: the second sentence alone on the strip.
async fn mid_answer(browser: &Browser) {
    let second = whole()[1].clone();
    browser.until(|shown| shown.lines == [second.clone()]).await;
    browser.shot("reply-mid").await;
}

/// Items 1, 2, 4 and 5 on the page's DOM: the sentences in order, one at a
/// time, each shown with its audio, the last kept a linger at least past
/// the audio.
fn on_the_page(shown: &[browser::Shown], wire: &Wire) {
    browser::bounded(shown, &["Ultraviolet"]);
    let texts: Vec<_> = browser::steady(shown)
        .iter()
        .map(|change| change.lines.join(" / "))
        .collect();
    let mut expected = whole();
    expected.push(String::new());
    assert_eq!(texts, expected, "what the page showed");
    let leads = page_leads(shown, wire);
    let end = echo::arrived(wire, "audio-stop").unwrap() + Duration::from_millis(REPLY_LEAD_MS.into());
    let cleared = ms(end, browser::emptied(shown, shown[0].at));
    writeln!(
        std::io::stdout(),
        "CAPTIONS page reply: shown_after_heard_ms={leads:?} cleared_after_audio_end_ms={cleared} changes={}",
        shown.len()
    )
    .unwrap();
    within_audio(&leads);
    assert!(
        cleared >= i64::from(LINGER_MS) - CLEAR_ALLOWANCE_MS,
        "the page cleared {cleared} ms after the audio"
    );
}

/// An event may show this long before its audio is estimated to start.
const EARLY_MS: i64 = 300;

/// No line more than a moment before its audio is heard, nor later than its
/// play-out allows.
fn within_audio(leads: &[i64]) {
    for lead in leads {
        assert!(
            *lead >= -EARLY_MS - CLOCK_ALLOWANCE_MS,
            "a line showed {lead} ms before its audio was heard"
        );
        // The Echo holds up to the reply lead before it plays what it was handed.
        let late = i64::from(REPLY_LEAD_MS) + CLEAR_ALLOWANCE_MS;
        assert!(*lead <= late, "a line showed {lead} ms after its audio was heard");
    }
}

/// Each sentence after the first replaces the one before with a clear at
/// the same moment. The last clear, the last event, is sent when the call
/// ends, after the reply's audio (the Echo plays what it holds, up to the
/// reply lead, after the stop), to take effect `caption_linger_ms` later.
fn lingered(captions: &[page::Caption], wire: &Wire) {
    let clears: Vec<_> = captions.iter().filter(|caption| caption.line.is_none()).collect();
    assert_eq!(
        clears.len(),
        SENTENCES.len(),
        "a clear before each next sentence, and the call's end"
    );
    for pair in captions
        .windows(2)
        .filter(|pair| pair[1].line.is_some_and(|line| line > 0))
    {
        // Sent together: the same lead from arrival to show time.
        let lead = |caption: &page::Caption| caption.shows - caption.arrived;
        let together = pair[0].line.is_none() && lead(&pair[0]) == lead(&pair[1]);
        assert!(together, "a sentence replaces the one before");
    }
    let lead = Duration::from_millis(REPLY_LEAD_MS.into());
    let last = clears.last().unwrap();
    let kept = ms(echo::arrived(wire, "audio-stop").unwrap() + lead, last.arrived);
    let linger = ms(last.arrived, last.shows);
    writeln!(
        std::io::stdout(),
        "CAPTIONS linger: end_sent_after_audio_end_ms={kept} cleared_after_end_ms={linger} linger_ms={LINGER_MS}"
    )
    .unwrap();
    assert!(kept >= -CLOCK_ALLOWANCE_MS, "{kept} ms");
    assert!(
        (linger - i64::from(LINGER_MS)).abs() <= CLOCK_ALLOWANCE_MS,
        "{linger} ms"
    );
}

/// Every scripted word, assistant and user, for the trace check.
pub(super) fn words() -> Vec<&'static str> {
    vec![
        "Ultraviolet",
        "Synthetic",
        "follows",
        "pattern",
        "last one",
        "Zebra-cut",
        "Never-shown",
    ]
}

/// Each sentence shows whole no earlier than its audio's first hand-off plus
/// the mouth delay, and no later than its audio's play-out plus the delay.
fn shown_with_audio(captions: &[page::Caption], wire: &Wire) {
    let mut leads = Vec::new();
    for (index, sentence) in whole().iter().enumerate() {
        let line = u64::try_from(index).unwrap();
        let first = captions.iter().find(|caption| caption.line == Some(line)).unwrap();
        assert_eq!(first.text, *sentence, "line {line} shows its sentence whole");
        let heard = echo::first_at(wire, threshold(index)) + Duration::from_millis(DELAY_MS);
        leads.push(ms(heard, first.shows));
    }
    writeln!(
        std::io::stdout(),
        "CAPTIONS shown_after_heard_ms={leads:?} delay_ms={DELAY_MS}"
    )
    .unwrap();
    within_audio(&leads);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_captions_off_sends_no_caption_events() {
    within(Box::pin(async {
        let stage = Stage::open(Settings::new(false, LINGER_MS)).await;
        let page = stage.page(true).await;
        let browser = Browser::open(stage.address).await;
        Box::pin(stage.call(answer)).await;
        // 6. With captions off, nothing is sent, even to a stream that asks,
        // and the page's strip never changes.
        assert_eq!(page.captions().len(), 0);
        assert_ne!(page.frames().len(), 0);
        assert_eq!(browser.shown().len(), 0);
        browser.close().await;
        page.stop();
        let rows = stage.finish(&words()).await;
        assert_eq!(replies(&rows).len(), 0);
        writeln!(
            std::io::stdout(),
            "CAPTIONS off: caption_events=0 caption_rows=0 page_changes=0"
        )
        .unwrap();
    }))
    .await;
}

/// How long after its audio was heard each sentence first showed on the page.
fn page_leads(shown: &[browser::Shown], wire: &Wire) -> Vec<i64> {
    whole()
        .iter()
        .enumerate()
        .map(|(index, sentence)| {
            let first = shown
                .iter()
                .find(|change| change.lines == [sentence.clone()])
                .expect("each sentence shows whole");
            let heard = echo::first_at(wire, threshold(index)) + Duration::from_millis(DELAY_MS);
            ms(heard, first.at)
        })
        .collect()
}
