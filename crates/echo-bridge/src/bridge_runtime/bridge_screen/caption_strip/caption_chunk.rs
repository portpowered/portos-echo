//! Cutting the agent's words into caption events: whole sentences, or
//! clause-sized parts of a long one, each fitting two lines of its script.
//! Line lengths follow the Netflix Timed Text Style Guide: 42 characters for
//! Latin scripts, 16 for Chinese and Korean, 13 for Japanese. A break falls at
//! a sentence's end first, then after a clause mark or before a conjunction,
//! then between words; never inside a word, and never leaving one or two
//! words alone (Ofcom and BBC subtitle guidance: each block reads as a whole).

/// The script an event is written in. It sets the line length, the reading
/// speed and the speaking rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Script {
    Latin,
    Chinese,
    Japanese,
    Korean,
}

impl Script {
    pub(super) const ALL: [Self; 4] = [Self::Latin, Self::Chinese, Self::Japanese, Self::Korean];

    /// Kana makes Japanese; hangul, Korean; other Han, Chinese; the rest is
    /// read as a Latin script.
    pub(crate) fn of(text: &str) -> Self {
        let (mut han, mut kana, mut hangul) = (0_usize, 0_usize, 0_usize);
        for char in text.chars() {
            match char {
                '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' => kana += 1,
                '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}' => hangul += 1,
                '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => han += 1,
                _ => {}
            }
        }
        if kana > 0 {
            Self::Japanese
        } else if hangul > 0 && hangul >= han {
            Self::Korean
        } else if han > 0 {
            Self::Chinese
        } else {
            Self::Latin
        }
    }

    pub(super) fn index(self) -> usize {
        Self::ALL.iter().position(|each| *each == self).unwrap_or(0)
    }

    /// Characters an event holds: two lines.
    pub(crate) fn event_chars(self) -> usize {
        2 * match self {
            Self::Latin => 42,
            Self::Chinese | Self::Korean => 16,
            Self::Japanese => 13,
        }
    }

    /// Words are separated by spaces, so breaks fall between them.
    pub(super) fn spaced(self) -> bool {
        matches!(self, Self::Latin | Self::Korean)
    }

    /// The fewest words (spaced) or characters a part may hold alone.
    fn least(self) -> usize {
        if self.spaced() { 3 } else { 4 }
    }
}

/// Words that open a clause: a break may fall before them.
const CONJUNCTIONS: [&str; 20] = [
    "and", "but", "or", "so", "yet", "because", "which", "who", "that", "while", "when", "where", "then", "if",
    "although", "though", "since", "unless", "until", "whereas",
];

/// Marks that end a clause: a break may fall after them.
fn clause_mark(char: char) -> bool {
    matches!(char, ',' | ';' | ':' | '、' | '，' | '；' | '：' | '—' | '–')
}

/// Marks a CJK line may not start with.
fn closing(char: char) -> bool {
    matches!(
        char,
        '、' | '。' | '，' | '！' | '？' | '；' | '：' | '」' | '』' | '）' | 'ー' | '…' | '・'
    )
}

/// The utterance's words not yet cut into events.
#[derive(Default)]
pub(super) struct Chunker {
    text: String,
}

impl Chunker {
    pub(super) fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub(super) fn clear(&mut self) {
        self.text.clear();
    }

    /// The next whole event and its script. With `done` no more words come,
    /// so the last sentence ends with the text.
    pub(super) fn next(&mut self, done: bool) -> Option<(String, Script)> {
        let lead = self.text.len() - self.text.trim_start().len();
        self.text.drain(..lead);
        let end = sentence_end(&self.text).or((done && !self.text.is_empty()).then_some(self.text.len()));
        let sentence = &self.text[..end.unwrap_or(self.text.len())];
        let script = Script::of(sentence);
        let cut = if sentence.chars().count() <= script.event_chars() {
            end?
        } else {
            split(sentence, script, end.is_some())
        };
        let rest = self.text.split_off(cut);
        let event = std::mem::replace(&mut self.text, rest);
        let event = event.trim_end();
        Some((event.to_owned(), Script::of(event)))
    }
}

/// Where the first whole sentence ends: after `。！？` or a newline, or after
/// `.!?` once a space follows. A reply's last delta has no space after its
/// end, so `.!?` also end the text, but for a full stop after a digit: that
/// may yet be a decimal point.
fn sentence_end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    let mut previous = ' ';
    while let Some((index, char)) = chars.next() {
        let ends = match (char, chars.peek()) {
            ('。' | '！' | '？' | '\n', _) | ('!' | '?', None) => true,
            ('.' | '!' | '?', Some((_, next))) => next.is_whitespace(),
            ('.', None) => !previous.is_ascii_digit(),
            _ => false,
        };
        previous = char;
        if ends {
            return Some(index + char.len_utf8());
        }
    }
    None
}

/// Where a sentence longer than an event breaks first: the strongest break
/// that fits, the latest of equals. A clause break counts only in the last
/// two thirds of the event, so the event is not left short. A `whole`
/// sentence also keeps enough words after the break.
fn split(sentence: &str, script: Script, whole: bool) -> usize {
    let cap = script.event_chars();
    let chars: Vec<(usize, char)> = sentence.char_indices().collect();
    let mut best: Option<(u8, usize)> = None;
    for count in 1..chars.len().min(cap + 1) {
        let (at, next) = chars[count];
        let previous = chars[count - 1].1;
        let Some(strength) = strength(sentence, script, previous, next, at) else {
            continue;
        };
        let (head, tail) = (&sentence[..at], sentence[at..].trim());
        if size(head, script) < script.least() || (whole && size(tail, script) < script.least()) {
            continue;
        }
        let strength = if count < cap / 3 { 0 } else { strength };
        if best.is_none_or(|(best, _)| strength >= best) {
            best = Some((strength, at));
        }
    }
    best.map(|(_, at)| at)
        .or_else(|| {
            let window = chars.get(cap).map_or(sentence.len(), |(at, _)| *at);
            sentence[..window].rfind(char::is_whitespace).filter(|at| *at > 0)
        })
        .unwrap_or_else(|| chars.get(cap).map_or(sentence.len(), |(at, _)| *at))
}

/// How good a break between `previous` and `next` (at byte `at`) is: 2
/// after a clause mark, 1 before a conjunction, 0 between words; none
/// inside a word.
fn strength(sentence: &str, script: Script, previous: char, next: char, at: usize) -> Option<u8> {
    if clause_mark(previous) && (next.is_whitespace() || !script.spaced()) {
        return Some(2);
    }
    if script.spaced() {
        if !next.is_whitespace() || previous.is_whitespace() {
            return None;
        }
        let word = sentence[at..].split_whitespace().next().unwrap_or("");
        let word = word.trim_matches(|char: char| !char.is_alphanumeric()).to_lowercase();
        return Some(u8::from(CONJUNCTIONS.contains(&word.as_str())));
    }
    (!previous.is_whitespace() && !next.is_whitespace() && !closing(next)).then_some(0)
}

/// Words in spaced scripts, characters in the others.
fn size(text: &str, script: Script) -> usize {
    if script.spaced() {
        text.split_whitespace().count()
    } else {
        text.chars().filter(|char| !char.is_whitespace()).count()
    }
}

#[cfg(test)]
#[path = "caption_chunk_tests.rs"]
mod tests;
