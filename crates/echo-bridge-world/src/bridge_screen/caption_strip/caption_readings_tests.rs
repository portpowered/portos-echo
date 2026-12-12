//! Each event's language and readings, Japanese's own event length and
//! reading speed, a very long reply in Latin and Chinese, and readings that
//! do not spell their line.
use super::*;

/// Each line event's language and segments.
fn annotated(sink: &Sink) -> Vec<(CaptionLang, Vec<CaptionSegment>)> {
    std::mem::take(&mut *sink.events.lock().unwrap())
        .into_iter()
        .filter_map(|event| match event.body {
            CaptionBody::Line { lang, segments, .. } => Some((lang, segments)),
            CaptionBody::Clear => None,
        })
        .collect()
}

fn ruby(text: &str, reading: &str) -> CaptionSegment {
    CaptionSegment::Ruby {
        text: text.into(),
        reading: reading.into(),
    }
}

fn bare(text: &str) -> CaptionSegment {
    CaptionSegment::Text { text: text.into() }
}

/// A Japanese reply: two-line events of 13 characters a line, each with its
/// readings, up for at least its Japanese reading time.
#[tokio::test(start_paused = true)]
async fn japanese_events_carry_readings_and_use_their_own_length_and_speed() {
    let mut voice = Voice::new(&echo_ruby::Builtin);
    voice.say("今日", false).await;
    voice
        .say(
            "は家で。今日はとても天気が良いので、公園まで歩いて行ってから図書館で本を読みます。",
            false,
        )
        .await;
    voice.frames(CUSHION + 1).await;
    let first = annotated(&voice.sink);
    assert_eq!(
        first,
        [(
            CaptionLang::Ja,
            vec![ruby("今日", "きょう"), bare("は"), ruby("家", "いえ"), bare("で。")]
        )]
    );
    voice.frames(400).await;
    let shown = voice.sink.take();
    assert_eq!(
        texts(&shown),
        [
            "今日はとても天気が良いので、",
            "公園まで歩いて行ってから図書館で本を読みます。"
        ]
    );
    // 14 characters at 8 a second, after the first's 0.833 s.
    let up = shown[3].2 - shown[1].2;
    assert!(up >= 1750, "{up}");
    voice.strip.end(Instant::now()).await;
    let row = &voice.strip.take_rows()[0];
    assert_eq!(
        (row["lines"].clone(), row["annotated"].clone(), row["lang"].clone()),
        (json!(3), json!(3), json!(["ja"]))
    );
}

#[tokio::test(start_paused = true)]
async fn with_readings_off_lines_are_bare_but_keep_their_language() {
    let mut voice = Voice::new(&echo_ruby::Bare);
    voice.say("안녕하세요, 같이 갈까요?", true).await;
    voice.frames(CUSHION + 1).await;
    assert_eq!(
        annotated(&voice.sink),
        [(CaptionLang::Ko, vec![bare("안녕하세요, 같이 갈까요?")])]
    );
    voice.strip.end(Instant::now()).await;
    let row = &voice.strip.take_rows()[0];
    assert_eq!(
        (row["annotated"].clone(), row["lang"].clone()),
        (json!(0), json!(["ko"]))
    );
}

/// A 400-character sentence with no mark but its end, then a long Chinese
/// one, all sent before their audio: every character shows, in order, in
/// events no longer than two lines of their script.
#[tokio::test(start_paused = true)]
async fn a_very_long_reply_shows_every_character_in_events_that_fit() {
    let mut voice = Voice::new(&echo_ruby::Bare);
    let words = [
        "keeper", "lamp", "harbour", "evening", "light", "ships", "stairs", "tide",
    ];
    let latin: Vec<&str> = (0..70).map(|index| words[index % words.len()]).collect();
    let latin = format!("{}.", latin.join(" "));
    let chinese = format!(
        "{}。",
        "我们明天早上八点在火车站门口见面然后一起坐车去山上看日出".repeat(3)
    );
    voice.say(&format!("{latin} {chinese}"), false).await;
    voice.frames(1500).await;
    voice.say("", true).await;
    voice.strip.settled(Instant::now()).await;
    voice.idle(60_000).await;
    let shown = voice.sink.take();
    let (latin_lines, cjk_lines): (Vec<&str>, Vec<&str>) = texts(&shown).into_iter().partition(|line| line.is_ascii());
    assert_eq!((latin_lines.join(" "), cjk_lines.concat()), (latin, chinese));
    assert!(
        latin_lines.iter().all(|line| line.chars().count() <= 84),
        "{latin_lines:?}"
    );
    assert!(cjk_lines.iter().all(|line| line.chars().count() <= 32), "{cjk_lines:?}");
    let row = &voice.strip.take_rows()[0];
    assert_eq!((row["skipped"].clone(), row["dropped"].clone()), (json!(0), json!(0)));
}

/// Pretends to read every line, with segments that do not spell it.
struct Wrong;

impl echo_ruby::Annotator for Wrong {
    fn annotate(&self, _: &str) -> (CaptionLang, Vec<CaptionSegment>) {
        (CaptionLang::Ja, vec![ruby("違う", "ちがう")])
    }
}

#[tokio::test(start_paused = true)]
async fn segments_that_do_not_spell_the_line_fall_back_to_its_bare_text() {
    let mut voice = Voice::new(&Wrong);
    voice.say("Kept as said.", true).await;
    voice.frames(CUSHION + 1).await;
    assert_eq!(annotated(&voice.sink), [(CaptionLang::Ja, vec![bare("Kept as said.")])]);
    assert!(spells(&[bare("ab"), ruby("c", "x")], "abc"));
    assert!(!spells(&[bare("ab")], "abc") && !spells(&[bare("abcd")], "abc"));
}
