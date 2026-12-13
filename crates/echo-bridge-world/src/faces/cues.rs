//! The cue table for faces from her words (owner, 2026-12-12): a few English
//! words and phrases a GPT-Live voice says, each mapped to a built-in face.
//! It is small and conservative on purpose, since no face is better than a
//! wrong one. A cue is found only once its last word is whole, so a word split
//! across transcript pieces is read once. A word that starts with a capital
//! letter inside a sentence is taken as a name ("Great Britain") and never
//! cues; a positive or sorry word right after a negation ("not great") never
//! cues either.

/// A cue's category, the only part of it the trace carries, and its face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cue {
    pub category: &'static str,
    pub face: &'static str,
}

/// "haha", "hehe".
pub const LAUGH: Cue = Cue {
    category: "laugh",
    face: "laughing",
};
/// "great", "awesome", "wonderful", "yay", "congratulations"…
pub const DELIGHT: Cue = Cue {
    category: "delight",
    face: "happy",
};
/// "hmm", "let me think", "let me see", "let me check", "let's see".
pub const PONDER: Cue = Cue {
    category: "ponder",
    face: "thinking",
};
/// "wow", "whoa", "oh!", "really?", "no way!".
pub const SURPRISE: Cue = Cue {
    category: "surprise",
    face: "surprised",
};
/// "sorry", "unfortunately", "sadly", "oh no".
pub const SORROW: Cue = Cue {
    category: "sorrow",
    face: "sad",
};

const DELIGHT_WORDS: [&str; 10] = [
    "great",
    "awesome",
    "wonderful",
    "fantastic",
    "amazing",
    "excellent",
    "yay",
    "hooray",
    "congratulations",
    "congrats",
];
const SORROW_WORDS: [&str; 3] = ["sorry", "unfortunately", "sadly"];
/// An utterance longer than this is not read further.
const MAX_BYTES: usize = 4_000;

/// One word of the utterance: lower case, its first character's place, the
/// character right after it, and how it was written.
struct Word {
    text: String,
    start: u64,
    after: Option<char>,
    whole: bool,
    capital: bool,
    /// It opens a sentence: no letter since the last `.`, `!` or `?`.
    opens: bool,
}

/// Reads one utterance's words as they come.
#[derive(Default)]
pub struct Scanner {
    text: String,
    /// Whole words already read.
    read: usize,
}

impl Scanner {
    /// Add `text` to the utterance (`done`: it is over, so its last word is
    /// whole) and return each new cue with the character where it starts.
    pub fn push(&mut self, text: &str, done: bool) -> Vec<(u64, Cue)> {
        if self.text.len() < MAX_BYTES {
            self.text.push_str(text);
        }
        let words = words(&self.text, done);
        let mut cues = Vec::new();
        while self.read < words.len() && words[self.read].whole {
            if let Some((first, cue)) = cue_at(&words, self.read) {
                cues.push((words[first].start, cue));
            }
            self.read += 1;
        }
        cues
    }
}

fn is_apostrophe(c: char) -> bool {
    c == '\'' || c == '\u{2019}'
}

fn words(text: &str, done: bool) -> Vec<Word> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let (mut at, mut opens) = (0, true);
    while at < chars.len() {
        if !chars[at].is_alphanumeric() {
            opens |= matches!(chars[at], '.' | '!' | '?');
            at += 1;
            continue;
        }
        let start = at;
        let mut word = String::new();
        while let Some(&c) = chars.get(at) {
            if c.is_alphanumeric() {
                word.extend(c.to_lowercase());
            } else if is_apostrophe(c) && chars.get(at + 1).is_some_and(|next| next.is_alphanumeric()) {
                word.push('\'');
            } else {
                break;
            }
            at += 1;
        }
        let after = chars.get(at).copied();
        // An apostrophe that ends the text may still join the next piece.
        let whole = match after {
            None => done,
            Some(c) if is_apostrophe(c) && at + 1 == chars.len() => done,
            Some(_) => true,
        };
        words.push(Word {
            text: word,
            start: u64::try_from(start).unwrap_or(u64::MAX),
            after,
            whole,
            capital: chars[start].is_uppercase(),
            opens,
        });
        opens = false;
    }
    words
}

/// The cue whose last word is `words[at]`, and the index of its first word.
fn cue_at(words: &[Word], at: usize) -> Option<(usize, Cue)> {
    let word = &words[at];
    // A word before this one in the same phrase: only spaces between them.
    let back = |n: usize| {
        let first = at.checked_sub(n)?;
        let spaced = words[first..at]
            .iter()
            .all(|word| word.after.is_some_and(char::is_whitespace));
        spaced.then(|| words[first].text.as_str())
    };
    let (one, two) = (back(1), back(2));
    if two == Some("let") && one == Some("me") && matches!(word.text.as_str(), "think" | "see" | "check") {
        return Some((at - 2, PONDER));
    }
    if one == Some("let's") && word.text == "see" {
        return Some((at - 1, PONDER));
    }
    if one == Some("oh") && word.text == "no" {
        return Some((at - 1, SORROW));
    }
    if one == Some("no") && word.text == "way" && matches!(word.after, Some('!' | '?')) {
        return Some((at - 1, SURPRISE));
    }
    // A name, or a word joined to the next one ("great-grandmother").
    if (word.capital && !word.opens) || word.after == Some('-') {
        return None;
    }
    let negated = [one, two]
        .into_iter()
        .flatten()
        .any(|before| matches!(before, "not" | "no" | "never") || before.ends_with("n't"));
    let cue = match word.text.as_str() {
        text if laughs(text) => LAUGH,
        // "Mm-hmm" agrees; it does not think.
        text if ponders(text)
            && !at
                .checked_sub(1)
                .is_some_and(|before| matches!(words[before].text.as_str(), "mm" | "mhm")) =>
        {
            PONDER
        }
        "wow" | "whoa" | "woah" => SURPRISE,
        "oh" if word.after == Some('!') => SURPRISE,
        "really" if word.after == Some('?') => SURPRISE,
        text if DELIGHT_WORDS.contains(&text) && !negated => DELIGHT,
        // "Sorry?" asks the user to say it again.
        text if SORROW_WORDS.contains(&text) && !negated && word.after != Some('?') => SORROW,
        _ => return None,
    };
    Some((at, cue))
}

/// "haha", "hahaha", "hahah", "hehe".
fn laughs(text: &str) -> bool {
    let repeats = |syllable: &[u8], rest: &str| {
        rest.len() >= 4 && rest.len().is_multiple_of(2) && rest.as_bytes().chunks(2).all(|pair| pair == syllable)
    };
    repeats(b"ha", text.strip_suffix('h').unwrap_or(text)) || repeats(b"he", text)
}

/// "hm", "hmm", "hmmm".
fn ponders(text: &str) -> bool {
    text.strip_prefix('h')
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte == b'm'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Vec<(u64, &'static str)> {
        Scanner::default()
            .push(text, true)
            .into_iter()
            .map(|(at, cue)| (at, cue.category))
            .collect()
    }

    #[test]
    fn each_cue_maps_to_its_face_at_its_first_words_place() {
        assert_eq!(
            [LAUGH, DELIGHT, PONDER, SURPRISE, SORROW].map(|cue| cue.face),
            ["laughing", "happy", "thinking", "surprised", "sad"]
        );
        assert_eq!(cues("Haha, that's great."), [(0, "laugh"), (13, "delight")]);
        assert_eq!(cues("Hmm. Let me think about it."), [(0, "ponder"), (5, "ponder")]);
        assert_eq!(cues("Let's see what's on."), [(0, "ponder")]);
        assert_eq!(
            cues("Wow, really? Oh! No way!"),
            [(0, "surprise"), (5, "surprise"), (13, "surprise"), (17, "surprise")]
        );
        assert_eq!(
            cues("Oh no, I'm sorry. Unfortunately it's shut."),
            [(0, "sorrow"), (11, "sorrow"), (18, "sorrow")]
        );
        assert_eq!(
            cues("Congrats! Yay, hehe, it\u{2019}s amazing"),
            [(0, "delight"), (10, "delight"), (15, "laugh"), (26, "delight")]
        );
    }

    #[test]
    fn plain_words_negations_names_and_questions_never_cue() {
        for text in [
            "The weather is not great today.",
            "That isn't so wonderful.",
            "I'm never sorry for asking.",
            "We visited Great Britain in May.",
            "Her great-grandmother was a sailor.",
            "Sorry? Could you say that again?",
            "Oh, I see. Really. There's no way to do that.",
            "Mm-hmm, I follow. Ha. He said hello.",
            "Today is sunny and warm.",
        ] {
            assert_eq!(cues(text), [], "{text}");
        }
    }

    #[test]
    fn a_word_split_across_pieces_cues_once_when_it_is_whole() {
        let mut scanner = Scanner::default();
        assert_eq!(scanner.push("That's gr", false), []);
        assert_eq!(scanner.push("eat", false), []);
        assert_eq!(scanner.push("! Let", false), [(7, DELIGHT)]);
        assert_eq!(scanner.push("'", false), []);
        assert_eq!(scanner.push("s see", false), []);
        assert_eq!(scanner.push("", true), [(14, PONDER)]);
        // A mark that ends a piece decides the word before it.
        let mut scanner = Scanner::default();
        assert_eq!(scanner.push("Really", false), []);
        assert_eq!(scanner.push("?", false), [(0, SURPRISE)]);
    }
}
