//! Captions of the agent's speech: optional, and separate from `ScreenFrame`.
//! The screen server sends each update as a named `caption` event, which
//! consumes no frame sequence number, only to streams that ask for captions.
//! Segments are inert text: a page never interprets them as markup.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The most text one line carries, in UTF-8 bytes; a sender splits longer sentences.
pub const MAX_LINE_BYTES: usize = 512;
/// The most segments one line carries.
pub const MAX_LINE_SEGMENTS: usize = 128;

/// One caption update, on the sender's clock like a mouth batch: `sent_ms` is
/// the clock's reading when the event left, so a receiver learns the offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CaptionEvent {
    pub sent_ms: u64,
    /// When the update should show: when its audio is heard.
    pub at_ms: u64,
    pub body: CaptionBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptionBody {
    /// The whole current sentence, replacing any earlier copy of sentence `line`.
    /// `done` marks the sentence complete. Lines count up within a run.
    Line {
        line: u64,
        lang: CaptionLang,
        segments: Vec<CaptionSegment>,
        done: bool,
    },
    /// Remove every line.
    Clear,
}

/// Plain text, or text with its reading drawn above it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CaptionSegment {
    Text { text: String },
    Ruby { text: String, reading: String },
}

/// The line's language, so a page picks the right glyph forms for unified Han
/// characters. `und` is any other text, which gets no readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CaptionLang {
    Und,
    Ja,
    ZhHans,
    ZhHant,
    Ko,
}

impl CaptionSegment {
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Text { text } | Self::Ruby { text, .. } => text,
        }
    }
}

impl CaptionBody {
    /// Whether a line is within the published caps; `Clear` always is.
    #[must_use]
    pub fn fits(&self) -> bool {
        match self {
            Self::Line { segments, .. } => {
                segments.len() <= MAX_LINE_SEGMENTS
                    && segments.iter().map(|segment| segment.text().len()).sum::<usize>() <= MAX_LINE_BYTES
            }
            Self::Clear => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CaptionBody, CaptionEvent, CaptionLang, CaptionSegment, MAX_LINE_BYTES, MAX_LINE_SEGMENTS};

    fn line(segments: Vec<CaptionSegment>) -> CaptionBody {
        CaptionBody::Line {
            line: 3,
            lang: CaptionLang::Ja,
            segments,
            done: false,
        }
    }

    #[test]
    fn line_wire_is_stable_and_ignores_unknown_fields() {
        let event = CaptionEvent {
            sent_ms: 1200,
            at_ms: 1440,
            body: line(vec![
                CaptionSegment::Ruby {
                    text: "今日".into(),
                    reading: "きょう".into(),
                },
                CaptionSegment::Text { text: "は".into() },
            ]),
        };
        let wire = r#"{"sent_ms":1200,"at_ms":1440,"body":{"kind":"line","line":3,"lang":"ja","segments":[{"kind":"ruby","text":"今日","reading":"きょう"},{"kind":"text","text":"は"}],"done":false}}"#;
        assert_eq!(serde_json::to_string(&event).unwrap(), wire);
        let extended = r#"{"sent_ms":1200,"later":1,"at_ms":1440,"body":{"kind":"line","line":3,"lang":"ja","style":"x","segments":[{"kind":"ruby","text":"今日","reading":"きょう","tone":2},{"kind":"text","text":"は"}],"done":false}}"#;
        assert_eq!(serde_json::from_str::<CaptionEvent>(extended).unwrap(), event);
    }

    #[test]
    fn clear_and_every_language_have_fixed_tags() {
        let clear = CaptionEvent {
            sent_ms: 5,
            at_ms: 9,
            body: CaptionBody::Clear,
        };
        assert_eq!(
            serde_json::to_string(&clear).unwrap(),
            r#"{"sent_ms":5,"at_ms":9,"body":{"kind":"clear"}}"#
        );
        let tags = [
            (CaptionLang::Und, "\"und\""),
            (CaptionLang::Ja, "\"ja\""),
            (CaptionLang::ZhHans, "\"zh-hans\""),
            (CaptionLang::ZhHant, "\"zh-hant\""),
            (CaptionLang::Ko, "\"ko\""),
        ];
        for (lang, wire) in tags {
            assert_eq!(serde_json::to_string(&lang).unwrap(), wire);
            assert_eq!(serde_json::from_str::<CaptionLang>(wire).unwrap(), lang);
        }
    }

    #[test]
    fn unknown_tags_and_missing_fields_are_rejected() {
        for body in [
            r#"{"kind":"scroll"}"#,
            r#"{"kind":"line","line":1,"lang":"fr","segments":[],"done":true}"#,
            r#"{"kind":"line","line":1,"lang":"ja","segments":[{"kind":"html","text":"<b>"}],"done":true}"#,
            r#"{"kind":"line","line":1,"lang":"ja","segments":[{"kind":"ruby","text":"今日"}],"done":true}"#,
            r#"{"kind":"line","line":-1,"lang":"ja","segments":[],"done":true}"#,
            r#"{"kind":"line","lang":"ja","segments":[],"done":true}"#,
            r#"{"line":1,"lang":"ja","segments":[],"done":true}"#,
        ] {
            assert!(serde_json::from_str::<CaptionBody>(body).is_err(), "{body}");
        }
        assert!(serde_json::from_str::<CaptionEvent>(r#"{"sent_ms":1,"body":{"kind":"clear"}}"#).is_err());
    }

    #[test]
    fn caps_count_text_bytes_and_segments() {
        let byte = |n: usize| CaptionSegment::Text { text: "a".repeat(n) };
        assert!(line(vec![byte(MAX_LINE_BYTES)]).fits());
        assert!(!line(vec![byte(MAX_LINE_BYTES - 1), byte(2)]).fits());
        assert!(line(vec![byte(1); MAX_LINE_SEGMENTS]).fits());
        assert!(!line(vec![byte(1); MAX_LINE_SEGMENTS + 1]).fits());
        // Readings are not counted against the text cap.
        let ruby = CaptionSegment::Ruby {
            text: "a".repeat(MAX_LINE_BYTES),
            reading: "b".repeat(64),
        };
        assert!(line(vec![ruby]).fits());
        assert!(CaptionBody::Clear.fits());
    }
}
