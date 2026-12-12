use super::*;

/// Every event the text holds once it is complete.
fn events(text: &str) -> Vec<String> {
    let mut chunker = Chunker::default();
    chunker.push(text);
    std::iter::from_fn(|| chunker.next(true))
        .map(|(event, _)| event)
        .collect()
}

#[test]
fn sentences_are_events_and_text_waits_for_its_sentence_to_end() {
    let mut chunker = Chunker::default();
    chunker.push("Hello. The Moon is 3.5");
    assert_eq!(chunker.next(false), Some(("Hello.".to_owned(), Script::Latin)));
    assert_eq!(chunker.next(false), None);
    chunker.push(" days away? 今日は。");
    assert_eq!(chunker.next(false).unwrap().0, "The Moon is 3.5 days away?");
    assert_eq!(chunker.next(false), Some(("今日は。".to_owned(), Script::Japanese)));
    chunker.push("Unfinished");
    assert_eq!(chunker.next(false), None);
    assert_eq!(chunker.next(true).unwrap().0, "Unfinished");
    assert_eq!(chunker.next(true), None);
}

#[test]
fn a_long_sentence_splits_after_a_clause_mark_or_before_a_conjunction() {
    let long = "The keeper climbed the long spiral stairs every single evening, \
        and he lit the great lamp before the ships came in.";
    assert_eq!(
        events(long),
        [
            "The keeper climbed the long spiral stairs every single evening,",
            "and he lit the great lamp before the ships came in.",
        ]
    );
    let conjunction = "We could walk along the river to the old market square near the station \
        because the buses are not running today at all.";
    assert_eq!(
        events(conjunction),
        [
            "We could walk along the river to the old market square near the station",
            "because the buses are not running today at all.",
        ]
    );
}

#[test]
fn no_part_is_left_with_one_or_two_words_and_every_part_fits_two_lines() {
    // The comma near the end would leave two words alone.
    let text = "Seventy one tiny paper boats drifted slowly down the long canal past the old mill, very far.";
    let parts = events(text);
    assert_eq!(parts.len(), 2);
    assert!(parts[1].split_whitespace().count() >= 3, "{parts:?}");
    let words = "word ".repeat(60);
    for part in events(&words) {
        assert!(part.chars().count() <= 84 && !part.ends_with(' '), "{part}");
    }
    // One word longer than an event is cut at the cap.
    let parts = events(&"x".repeat(100));
    assert_eq!(parts.iter().map(String::len).collect::<Vec<_>>(), [84, 16]);
}

#[test]
fn cjk_uses_its_own_line_length_and_breaks_after_its_clause_marks() {
    let chinese = "我们明天早上八点在火车站门口见面，然后一起坐车去山上看日出和云海，好吗？";
    let parts = events(chinese);
    assert_eq!(
        parts,
        [
            "我们明天早上八点在火车站门口见面，",
            "然后一起坐车去山上看日出和云海，好吗？"
        ]
    );
    assert!(parts.iter().all(|part| part.chars().count() <= 32));
    let japanese = "今日はとても天気が良いので、公園まで歩いて行ってから図書館で本を読みます。";
    let parts = events(japanese);
    assert_eq!(
        parts,
        [
            "今日はとても天気が良いので、",
            "公園まで歩いて行ってから図書館で本を読みます。"
        ]
    );
    assert_eq!(Script::of(&parts[0]), Script::Japanese);
    assert_eq!(Script::of("안녕하세요, 같이 갈까요?"), Script::Korean);
    assert_eq!(Script::of("我爱Rust！"), Script::Chinese);
}

/// A very long sentence with no mark but its end is cut between words, and
/// a long CJK one between characters: every character is in some event, in
/// order, and no event is longer than two lines of its script.
#[test]
fn a_very_long_sentence_leaves_nothing_out_and_every_event_fits_two_lines() {
    let words = [
        "keeper", "lamp", "harbour", "evening", "light", "ships", "stairs", "tide",
    ];
    let long: Vec<&str> = (0..70).map(|index| words[index % words.len()]).collect();
    let long = format!("{}.", long.join(" "));
    assert!(long.chars().count() >= 400);
    let parts = events(&long);
    assert_eq!(parts.join(" "), long);
    assert!(
        parts.len() >= 5 && parts.iter().all(|part| part.chars().count() <= 84),
        "{parts:?}"
    );
    let chinese = format!(
        "{}。",
        "我们明天早上八点在火车站门口见面然后一起坐车去山上看日出".repeat(4)
    );
    let japanese = format!("{}。", "今日はとても天気が良いので公園まで歩いて行きます".repeat(4));
    for (text, cap) in [(chinese, 32), (japanese, 26)] {
        let parts = events(&text);
        assert_eq!(parts.concat(), text);
        assert!(
            parts.len() >= 4 && parts.iter().all(|part| part.chars().count() <= cap),
            "{parts:?}"
        );
    }
}
