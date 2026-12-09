//! Item 8: a Japanese, a Chinese and a Korean reply arrive on the stream as
//! ruby segments equal to echo-ruby's golden lines; with
//! `caption_readings = "off"` the same sentences arrive bare, still tagged
//! with their language. The trace holds counts and language tags only. The
//! paired page shows the same: each whole sentence's ruby is the golden ruby,
//! none with readings off, and never the no-font notice.
use super::*;
use echo_config::CaptionReadings;
use echo_screen_contract::caption::{CaptionLang, CaptionSegment};

/// echo-ruby's golden lines, shared with its own tests.
const GOLDEN: &str = include_str!("../../../echo-ruby/tests/golden.json");
/// The golden cases replayed here: the T5 prompts' sentences.
const CASES: [&str; 3] = ["ja-t5", "zh-hans-t5", "ko-t5"];
const LINGER_MS: u32 = 300;

struct Golden {
    name: String,
    sentence: String,
    lang: CaptionLang,
    segments: Vec<CaptionSegment>,
}

fn golden() -> Vec<Golden> {
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    CASES
        .iter()
        .map(|name| {
            let cases = golden["cases"].as_array().unwrap();
            let case = cases.iter().find(|case| case["name"] == *name).unwrap();
            Golden {
                name: (*name).to_owned(),
                sentence: case["sentence"].as_str().unwrap().to_owned(),
                lang: serde_json::from_value(case["lang"].clone()).unwrap(),
                segments: serde_json::from_value(case["segments"].clone()).unwrap(),
            }
        })
        .collect()
}

/// The sentences, then every reading, for the trace check.
fn words(cases: &[Golden]) -> Vec<String> {
    let mut words = vec![reply::USER.to_owned()];
    for case in cases {
        words.push(case.sentence.clone());
        words.extend(case.segments.iter().filter_map(|segment| match segment {
            CaptionSegment::Ruby { reading, .. } => Some(reading.clone()),
            CaptionSegment::Text { .. } => None,
        }));
    }
    words
}

/// One reply speaking `sentences`, each ended by a newline and said over 2 s.
/// Each sentence's first two characters go before its audio, the rest eight
/// frames in: the sentence shows whole, never its first characters alone
/// (今日 alone reads as Chinese).
async fn speak(script: Script, sentences: Vec<String>) {
    script.said("user", reply::USER, true).await;
    for sentence in &sentences {
        let split = sentence.char_indices().nth(2).map_or(sentence.len(), |(at, _)| at);
        script.said("assistant", &sentence[..split], false).await;
        script.paced(8, 6000).await;
        script
            .said("assistant", &format!("{}\n", &sentence[split..]), false)
            .await;
        script.paced(92, 6000).await;
    }
    script.done(&sentences.join("\n")).await;
}

/// Each line's last update, in line order; each must end done.
fn finals(captions: &[page::Caption]) -> Vec<page::Caption> {
    let mut finals: Vec<page::Caption> = Vec::new();
    for caption in captions.iter().filter(|caption| caption.line.is_some()) {
        match finals.iter_mut().find(|last| last.line == caption.line) {
            Some(last) => *last = caption.clone(),
            None => finals.push(caption.clone()),
        }
    }
    assert!(finals.iter().all(|caption| caption.done), "every line ends done");
    finals
}

fn rubies(segments: &[CaptionSegment]) -> usize {
    segments
        .iter()
        .filter(|segment| matches!(segment, CaptionSegment::Ruby { .. }))
        .count()
}

/// A line's `[text, reading]` ruby pairs, as the page reports them.
fn pairs(segments: &[CaptionSegment]) -> Vec<(String, String)> {
    segments
        .iter()
        .filter_map(|segment| match segment {
            CaptionSegment::Ruby { text, reading } => Some((text.clone(), reading.clone())),
            CaptionSegment::Text { .. } => None,
        })
        .collect()
}

/// Wait until the page shows `sentence` whole, then take the shot `name`
/// while the answer still plays.
async fn whole(browser: &Browser, sentence: &str, name: &str) {
    browser
        .until(|shown| shown.lines.iter().any(|line| line == sentence))
        .await;
    browser.shot(name).await;
}

/// Item 8 on the page: every change that showed `case`'s sentence whole
/// carried `ruby` as its readings. A screen with no CJK font shows a notice
/// instead, which fails here by name.
fn on_the_page(shown: &[browser::Shown], case: &Golden, mode: &str, ruby: &[(String, String)]) {
    browser::bounded(shown, &[reply::USER, "has no font for it"]);
    let seen: Vec<_> = shown
        .iter()
        .filter_map(|change| {
            let at = change.lines.iter().position(|line| *line == case.sentence)?;
            Some(&change.ruby[at])
        })
        .collect();
    writeln!(
        std::io::stdout(),
        "CAPTIONS page readings: case={} mode={mode} whole_changes={} ruby={:?}",
        case.name,
        seen.len(),
        seen.last().map_or(0, |pairs| pairs.len()),
    )
    .unwrap();
    assert!(!seen.is_empty(), "{}: the page showed the sentence whole", case.name);
    for pairs in seen {
        assert_eq!(pairs, ruby, "{}: the page's readings", case.name);
    }
}

fn tag(lang: CaptionLang) -> Value {
    serde_json::to_value(lang).unwrap()
}

fn summary(mode: &str, case: &Golden, line: &page::Caption, row: &Value) {
    writeln!(
        std::io::stdout(),
        "CAPTIONS readings: case={} mode={mode} lang={} segments={} ruby={} annotated={} row_lang={}",
        case.name,
        tag(line.lang).as_str().unwrap(),
        line.segments.len(),
        rubies(&line.segments),
        row["annotated"],
        row["lang"],
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_readings_auto_show_golden_ruby_for_ja_zh_ko() {
    within(Box::pin(auto())).await;
}

/// One reply per language, each its own call.
async fn auto() {
    let cases = golden();
    let stage = Stage::open(Settings::new(true, LINGER_MS)).await;
    let page = stage.page(true).await;
    let browser = Browser::open(stage.address).await;
    let mut lines = Vec::new();
    for (index, case) in cases.iter().enumerate() {
        lines.push(Box::pin(one_reply(&stage, &page, &browser, case, index)).await);
    }
    let shown = browser.shown();
    browser.close().await;
    page.stop();
    for case in &cases {
        on_the_page(&shown, case, "auto", &pairs(&case.segments));
    }
    let words = words(&cases);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let rows = replies(&stage.finish(&words).await);
    assert_eq!(rows.len(), cases.len(), "one row per reply");
    for ((case, line), row) in cases.iter().zip(&lines).zip(&rows) {
        summary("auto", case, line, row);
        // 8. The readings are the golden ones, with the golden language.
        assert_eq!(
            (line.lang, &line.segments),
            (case.lang, &case.segments),
            "{}",
            case.name
        );
        assert!(rubies(&line.segments) > 0, "{}", case.name);
        let counts = (&row["lines"], &row["annotated"], &row["lang"], &row["dropped"]);
        assert_eq!(counts, (&json!(1), &json!(1), &json!([tag(case.lang)]), &json!(0)));
    }
}

/// The `index`th reply, speaking `case`'s sentence, shot on the page while
/// it plays; its line's last update on the stream.
async fn one_reply(stage: &Stage, page: &Page, browser: &Browser, case: &Golden, index: usize) -> page::Caption {
    let start = page.captions().len();
    let sentence = vec![case.sentence.clone()];
    let shot = format!("readings-{}", &case.name[..2]);
    tokio::join!(
        Box::pin(stage.call(|script| speak(script, sentence))),
        whole(browser, &case.sentence, &shot)
    );
    page.cleared(index + 1).await;
    browser.emptied(index + 1).await;
    let finals = finals(&page.captions()[start..]);
    assert_eq!(finals.len(), 1, "{}: one line", case.name);
    finals[0].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "T3 real Wyoming client, loopback device and screen server"]
async fn caption_e2e_readings_off_send_bare_text_with_its_language() {
    within(Box::pin(off())).await;
}

/// The three sentences in one reply, with readings off.
async fn off() {
    let cases = golden();
    let stage = Stage::open(Settings {
        readings: CaptionReadings::Off,
        ..Settings::new(true, LINGER_MS)
    })
    .await;
    let page = stage.page(true).await;
    let browser = Browser::open(stage.address).await;
    let sentences = cases.iter().map(|case| case.sentence.clone()).collect();
    tokio::join!(
        Box::pin(stage.call(|script| speak(script, sentences))),
        whole(&browser, &cases[2].sentence, "readings-off")
    );
    // Each sentence after the first replaces the one before; the call's end clears the last.
    page.cleared(cases.len()).await;
    browser.emptied(1).await;
    let lines = finals(&page.captions());
    let shown = browser.shown();
    browser.close().await;
    page.stop();
    for case in &cases {
        on_the_page(&shown, case, "off", &[]);
    }
    let words = words(&cases);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let rows = replies(&stage.finish(&words).await);
    assert_eq!((rows.len(), lines.len()), (1, cases.len()));
    let row = &rows[0];
    for (case, line) in cases.iter().zip(&lines) {
        summary("off", case, line, row);
        // 8. Off: one bare segment per line, still in its language.
        let bare = vec![CaptionSegment::Text {
            text: case.sentence.clone(),
        }];
        assert_eq!((line.lang, &line.segments), (case.lang, &bare), "{}", case.name);
    }
    let langs: Vec<Value> = cases.iter().map(|case| tag(case.lang)).collect();
    let counts = (&row["lines"], &row["annotated"], &row["lang"]);
    assert_eq!(counts, (&json!(3), &json!(0), &json!(langs)));
}
