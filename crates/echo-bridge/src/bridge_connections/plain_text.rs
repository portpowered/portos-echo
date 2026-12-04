//! HTML to plain text for connector results the runner asks to render (MCP
//! connections Task 14). The screen shows email bodies as plain text, never as
//! HTML: scripts, styles and comments go with their content, every picture
//! goes (tracking pixels with them), a link keeps its words and shows its
//! address after them, and paragraphs, line breaks and list items stay apart.
//! A small hand-written scanner: no HTML parser is in the lockfile.

/// Elements whose content is never text.
const HIDDEN: [&str; 6] = ["script", "style", "title", "noscript", "template", "svg"];
/// Elements that start a paragraph: a blank line before and after.
const PARAGRAPHS: [&str; 16] = [
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "table",
    "blockquote",
    "pre",
    "hr",
    "section",
    "article",
    "dl",
];
/// Elements that start a line.
const LINES: [&str; 8] = ["div", "tr", "dt", "dd", "header", "footer", "center", "address"];
/// Invisible characters email templates pad their preview text with.
const INVISIBLE: [char; 6] = ['\u{034f}', '\u{00ad}', '\u{200b}', '\u{200c}', '\u{200d}', '\u{feff}'];

/// The text of an HTML document or fragment, with paragraphs apart.
pub(crate) fn plain_text(html: &str) -> String {
    let mut writer = Writer::default();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        writer.text(&rest[..at]);
        rest = &rest[at..];
        if let Some((tag, after)) = Tag::read(rest) {
            rest = writer.tag(&tag, after);
        } else {
            writer.text("<");
            rest = &rest[1..];
        }
    }
    writer.text(rest);
    writer.finish()
}

/// One start or end tag, or a comment or declaration to skip.
struct Tag {
    name: String,
    end: bool,
    href: Option<String>,
}

impl Tag {
    /// The tag at the start of `input` and what follows it; `None` when the
    /// `<` starts no tag and is text.
    fn read(input: &str) -> Option<(Self, &str)> {
        if let Some(comment) = input.strip_prefix("<!--") {
            let after = comment.find("-->").map_or("", |at| &comment[at + 3..]);
            return Some((Self::skipped(), after));
        }
        let body = input.strip_prefix('<')?;
        let (end, body) = body.strip_prefix('/').map_or((false, body), |body| (true, body));
        let first = body.chars().next()?;
        if first == '!' || first == '?' {
            let after = body.find('>').map_or("", |at| &body[at + 1..]);
            return Some((Self::skipped(), after));
        }
        if !first.is_ascii_alphabetic() {
            return None;
        }
        let close = closing_bracket(body);
        let inside = &body[..close];
        let after = body.get(close + 1..).unwrap_or("");
        let name_end = inside
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(inside.len());
        let name = inside[..name_end].to_ascii_lowercase();
        let href = (name == "a" && !end)
            .then(|| attribute(&inside[name_end..], "href"))
            .flatten();
        Some((Self { name, end, href }, after))
    }

    fn skipped() -> Self {
        Self {
            name: String::new(),
            end: false,
            href: None,
        }
    }
}

/// Where the tag's `>` is, outside quoted attribute values.
fn closing_bracket(body: &str) -> usize {
    let mut quote = None;
    for (at, c) in body.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if c == open => quote = None,
            (None, '>') => return at,
            _ => {}
        }
    }
    body.len()
}

/// The decoded value of attribute `wanted`, quoted or not.
fn attribute(attributes: &str, wanted: &str) -> Option<String> {
    let mut rest = attributes;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        let name_end = rest.find(|c: char| c.is_whitespace() || c == '=' || c == '>' || c == '/')?;
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let Some(value) = rest.strip_prefix('=') else {
            if name.is_empty() {
                return None;
            }
            continue;
        };
        let value = value.trim_start();
        let (raw, after) = if let Some(quote @ ('"' | '\'')) = value.chars().next() {
            let inner = &value[1..];
            let end = inner.find(quote).unwrap_or(inner.len());
            (&inner[..end], inner.get(end + 1..).unwrap_or(""))
        } else {
            let end = value.find(char::is_whitespace).unwrap_or(value.len());
            (&value[..end], &value[end..])
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(decode(raw).trim().to_owned());
        }
        rest = after;
    }
}

/// The text so far, with whitespace collapsed and breaks held until text follows.
#[derive(Default)]
struct Writer {
    out: String,
    space: bool,
    breaks: usize,
    pre: usize,
    /// The open link: its address and where its words start in `out`.
    link: Option<(String, usize)>,
}

impl Writer {
    /// Handle one tag; returns where reading goes on.
    fn tag<'a>(&mut self, tag: &Tag, after: &'a str) -> &'a str {
        let name = tag.name.as_str();
        if !tag.end && HIDDEN.contains(&name) {
            return skip_element(name, after);
        }
        match name {
            "br" => self.breaks = (self.breaks + 1).min(2),
            "li" if !tag.end => {
                self.line(1);
                self.word("- ");
            }
            "td" | "th" => self.space = true,
            "pre" => {
                self.pre = if tag.end {
                    self.pre.saturating_sub(1)
                } else {
                    self.pre + 1
                };
                self.line(2);
            }
            "a" if tag.end => self.close_link(),
            "a" => {
                self.close_link();
                if let Some(href) = tag.href.clone().filter(|href| shown(href)) {
                    self.link = Some((href, self.out.len()));
                }
            }
            _ if PARAGRAPHS.contains(&name) => self.line(2),
            _ if LINES.contains(&name) => self.line(1),
            _ => {}
        }
        after
    }

    fn close_link(&mut self) {
        let Some((href, start)) = self.link.take() else {
            return;
        };
        let words = self.out.get(start..).unwrap_or("").trim();
        if !words.is_empty() && words != href {
            self.space = true;
            self.word(&format!("({href})"));
        }
    }

    fn line(&mut self, breaks: usize) {
        self.breaks = self.breaks.max(breaks);
        self.space = false;
    }

    fn text(&mut self, raw: &str) {
        for c in decode(raw).chars().filter(|c| !INVISIBLE.contains(c)) {
            if self.pre > 0 && c == '\n' {
                self.breaks = (self.breaks + 1).min(2);
            } else if c.is_whitespace() && (self.pre == 0 || c != ' ') {
                self.space = true;
            } else {
                let mut buffer = [0; 4];
                self.word(c.encode_utf8(&mut buffer));
            }
        }
    }

    /// Append visible text after any pending break or space.
    fn word(&mut self, text: &str) {
        if !self.out.is_empty() {
            if self.breaks > 0 {
                self.out.truncate(self.out.trim_end_matches(' ').len());
                self.out.push_str(&"\n".repeat(self.breaks));
            } else if self.space && !self.out.ends_with([' ', '\n']) {
                self.out.push(' ');
            }
        }
        self.breaks = 0;
        self.space = false;
        self.out.push_str(text);
    }

    fn finish(mut self) -> String {
        self.close_link();
        self.out.trim().to_owned()
    }
}

/// What follows the end tag of `name`; nothing when it never ends.
fn skip_element<'a>(name: &str, after: &'a str) -> &'a str {
    let lower = after.to_ascii_lowercase();
    let close = format!("</{name}");
    match lower.find(&close) {
        Some(at) => {
            let tail = &after[at..];
            tail.find('>').map_or("", |end| &tail[end + 1..])
        }
        None => "",
    }
}

/// Only web addresses are shown after a link's words.
fn shown(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Decode the character references email bodies use.
fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|end| *end <= 10);
        if let Some((c, end)) = end.and_then(|end| reference(&rest[1..end]).map(|c| (c, end))) {
            out.push(c);
            rest = &rest[end + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|c| *c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        "shy" => '\u{00ad}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "hellip" => '\u{2026}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bull" => '\u{2022}',
        "middot" => '\u{00b7}',
        "copy" => '\u{00a9}',
        "reg" => '\u{00ae}',
        "trade" => '\u{2122}',
        "euro" => '\u{20ac}',
        "pound" => '\u{00a3}',
        _ => return None,
    })
}

#[cfg(test)]
#[path = "plain_text_tests.rs"]
mod tests;
