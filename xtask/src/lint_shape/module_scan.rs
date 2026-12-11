//! Which top-level modules of a crate reference which others, read lexically (ADR 0056). Comments and literals
//! are blanked, `mod` declarations are followed (with `#[path]`), `#[cfg(test)]` items are skipped, and every
//! `crate::` or `super::` path and `use` tree names the top-level module and the item it reaches.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Reference {
    pub from: String,
    pub to: String,
    /// The target module and its path up to the first type-like segment, such as `bridge_wake::park::Episode`.
    pub item: String,
    pub file: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Scan {
    pub modules: BTreeSet<String>,
    pub references: BTreeSet<Reference>,
}

pub type Read<'a> = dyn FnMut(&str) -> Result<Vec<u8>, String> + 'a;

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn at(text: &[char], i: usize, word: &str) -> bool {
    word.chars().enumerate().all(|(k, c)| text.get(i + k) == Some(&c))
}

fn closing(text: &[char], from: usize, quote: char) -> usize {
    let mut i = from;
    while i < text.len() && text[i] != quote {
        i += if text[i] == '\\' { 2 } else { 1 };
    }
    (i + 1).min(text.len())
}

fn raw_end(text: &[char], i: usize) -> Option<usize> {
    let before = |k: usize| k.checked_sub(1).and_then(|k| text.get(k)).copied();
    let prefixed = matches!(before(i), Some('b' | 'c')) && !before(i - 1).is_some_and(ident);
    if text.get(i) != Some(&'r') || (before(i).is_some_and(ident) && !prefixed) {
        return None;
    }
    let hashes = text[i + 1..].iter().take_while(|&&c| c == '#').count();
    if text.get(i + 1 + hashes) != Some(&'"') {
        return None;
    }
    let close: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
    let mut j = i + 2 + hashes;
    while j < text.len() && !at(text, j, &close) {
        j += 1;
    }
    Some((j + close.chars().count()).min(text.len()))
}

/// Where a comment or literal starting at `i` ends, or `i` when none starts there.
fn literal_end(text: &[char], i: usize) -> usize {
    if at(text, i, "//") {
        return text[i..].iter().position(|&c| c == '\n').map_or(text.len(), |n| i + n);
    }
    if at(text, i, "/*") {
        let (mut depth, mut j) = (0usize, i);
        while j < text.len() {
            if at(text, j, "/*") {
                depth += 1;
                j += 2;
            } else if at(text, j, "*/") {
                depth -= 1;
                j += 2;
                if depth == 0 {
                    return j;
                }
            } else {
                j += 1;
            }
        }
        return text.len();
    }
    if let Some(end) = raw_end(text, i) {
        return end;
    }
    match (text[i], text.get(i + 1), text.get(i + 2)) {
        ('"', ..) => closing(text, i + 1, '"'),
        ('\'', Some('\\'), _) => closing(text, i + 3, '\''),
        ('\'', Some(_), Some('\'')) => i + 3,
        _ => i,
    }
}

/// The source with comments and literals replaced by spaces, newlines kept, index for index.
pub fn blank(source: &str) -> Vec<char> {
    let text: Vec<char> = source.chars().collect();
    let mut out = text.clone();
    let mut i = 0;
    while i < text.len() {
        let end = literal_end(&text, i);
        if end > i {
            for c in out[i..end].iter_mut().filter(|c| **c != '\n') {
                *c = ' ';
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn matching(text: &[char], open: usize) -> usize {
    let mut depth = 0usize;
    for (k, &c) in text.iter().enumerate().skip(open) {
        match c {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return k;
                }
            }
            _ => {}
        }
    }
    text.len()
}

struct Item {
    attrs: Vec<(usize, usize)>,
    start: usize,
    end: usize,
    body: Option<(usize, usize)>,
}

fn item_end(text: &[char], start: usize, end: usize) -> (usize, Option<(usize, usize)>) {
    let mut k = start;
    while k < end {
        match text[k] {
            ';' => return (k + 1, None),
            '{' => {
                let close = matching(text, k).min(end);
                return ((close + 1).min(end), Some((k + 1, close)));
            }
            '(' | '[' => k = matching(text, k) + 1,
            _ => k += 1,
        }
    }
    (end, None)
}

fn items(text: &[char], start: usize, end: usize) -> Vec<Item> {
    let (mut out, mut attrs, mut i) = (Vec::new(), Vec::new(), start);
    while i < end {
        if text[i].is_whitespace() || text[i] == ';' {
            i += 1;
        } else if text[i] == '#' {
            let open = text[i..end].iter().position(|&c| c == '[').map_or(end, |n| i + n);
            let close = matching(text, open).min(end);
            if text.get(i + 1) != Some(&'!') {
                attrs.push((i, close));
            }
            i = close + 1;
        } else {
            let (next, body) = item_end(text, i, end);
            out.push(Item {
                attrs: std::mem::take(&mut attrs),
                start: i,
                end: next,
                body,
            });
            i = next;
        }
    }
    out
}

fn words(text: &[char], start: usize, end: usize) -> Vec<String> {
    let flat: String = text[start..end].iter().collect();
    flat.split(|c: char| !ident(c))
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn cfg_test(text: &[char], attrs: &[(usize, usize)]) -> bool {
    attrs.iter().any(|&(a, b)| words(text, a, b) == ["cfg", "test"])
}

fn path_attr(source: &[char], attrs: &[(usize, usize)]) -> Option<String> {
    attrs.iter().find_map(|&(a, b)| {
        let flat: String = source[a..b].iter().collect();
        let rest = flat.trim_start_matches(['#', '[', ' ']).strip_prefix("path")?;
        let (_, quoted) = rest.split_once('"')?;
        quoted.split_once('"').map(|(path, _)| path.to_string())
    })
}

/// The module name of `mod name;` or `mod name {`, after any visibility.
fn module_decl(text: &[char], item: &Item) -> Option<String> {
    let header_end = item.body.map_or(item.end, |(open, _)| open);
    let header = words(text, item.start, header_end);
    let mut rest = header.as_slice();
    if rest.first().is_some_and(|w| w == "pub") {
        rest = &rest[1..];
        while rest
            .first()
            .is_some_and(|w| ["crate", "super", "self", "in"].contains(&w.as_str()))
        {
            rest = &rest[1..];
        }
    }
    match rest {
        [m, name] if m == "mod" => Some(name.clone()),
        _ => None,
    }
}

fn read_path(text: &[char], mut i: usize, end: usize) -> (Vec<String>, usize) {
    let mut segments = Vec::new();
    loop {
        let start = i;
        while i < end && ident(text[i]) {
            i += 1;
        }
        if i > start {
            segments.push(text[start..i].iter().collect());
        } else if text.get(i) == Some(&'*') {
            segments.push("*".to_string());
            i += 1;
        }
        if i > start && at(text, i, "::") && text.get(i + 2).is_some_and(|&c| ident(c) || c == '*') {
            i += 2;
        } else {
            return (segments, i);
        }
    }
}

/// Every path a `use` tree names, with its alias: `a::{b, c::{self, D as E}}`.
fn tree(text: &[char], start: usize, end: usize, prefix: &[String], out: &mut Vec<(Vec<String>, Option<String>)>) {
    let mut i = start;
    while i < end {
        if !(ident(text[i]) || text[i] == '*' || text[i] == '{') {
            i += 1;
            continue;
        }
        let (segments, next) = read_path(text, i, end);
        let mut path: Vec<String> = prefix.iter().cloned().chain(segments).collect();
        let after = next + text[next..end].iter().take_while(|c| c.is_whitespace()).count();
        if at(text, after, "::{") || text.get(after) == Some(&'{') {
            let open = if text[after] == '{' { after } else { after + 2 };
            let close = matching(text, open).min(end);
            tree(text, open + 1, close, &path, out);
            i = close + 1;
            continue;
        }
        if path.last().is_some_and(|s| s == "self") {
            path.pop();
        }
        // A leaf runs to the next comma at this level: `D as E,`.
        let comma = text[next..end].iter().position(|&c| c == ',').map_or(end, |n| next + n);
        let tail = words(text, next, comma);
        let alias = (tail.first().is_some_and(|w| w == "as"))
            .then(|| tail.get(1).cloned())
            .flatten();
        out.push((path, alias));
        i = comma + 1;
    }
}

/// Every `crate::` and `super::` path in a range, `use` trees expanded.
fn paths(text: &[char], start: usize, end: usize) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        let boundary = i == 0 || !(ident(text[i - 1]) || text[i - 1] == '$' || text[i - 1] == ':');
        if boundary && (at(text, i, "crate::") || at(text, i, "super::")) {
            let (head, next) = read_path(text, i, end);
            if at(text, next, "::{") {
                let close = matching(text, next + 2).min(end);
                let mut expanded = Vec::new();
                tree(text, next + 3, close, &head, &mut expanded);
                out.extend(expanded.into_iter().map(|(path, _)| path));
                i = close + 1;
            } else {
                out.push(head);
                i = next.max(i + 1);
            }
        } else {
            i += 1;
        }
    }
    out
}

fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

#[derive(Clone)]
struct Scope {
    /// Module path below the crate root; the first segment is the top-level module.
    module: Vec<String>,
    file: String,
    /// Where a `#[path]` in this scope is relative to, and where an unattributed child file is looked up.
    attr_dir: String,
    child_dir: String,
}

fn dir_of(file: &str) -> String {
    file.rsplit_once('/')
        .map_or_else(String::new, |(dir, _)| dir.to_string())
}

fn file_scope(module: Vec<String>, file: String, owns_dir: bool) -> Scope {
    let dir = dir_of(&file);
    let stem = file
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".rs")
        .to_string();
    let child_dir = if owns_dir { dir.clone() } else { format!("{dir}/{stem}") };
    Scope {
        module,
        file,
        attr_dir: dir,
        child_dir,
    }
}

struct Walker<'r, 'a> {
    read: &'r mut Read<'a>,
    scan: Scan,
    /// Names the crate root re-exports from its own modules, such as `world_witness` → `bridge_world::witness`.
    aliases: BTreeMap<String, Vec<String>>,
}

impl Walker<'_, '_> {
    fn load(&mut self, file: &str) -> Result<(Vec<char>, Vec<char>), String> {
        let bytes = (self.read)(file)?;
        let source = String::from_utf8(bytes).map_err(|_| format!("{file}: invalid UTF-8"))?;
        Ok((source.chars().collect(), blank(&source)))
    }

    fn child(&mut self, scope: &Scope, source: &[char], item: &Item, name: &str) -> Scope {
        let module: Vec<String> = scope.module.iter().cloned().chain([name.to_string()]).collect();
        if let Some(path) = path_attr(source, &item.attrs) {
            return file_scope(module, normalize(&format!("{}/{path}", scope.attr_dir)), true);
        }
        let flat = normalize(&format!("{}/{name}.rs", scope.child_dir));
        if (self.read)(&flat).is_ok() {
            return file_scope(module, flat, false);
        }
        file_scope(module, normalize(&format!("{}/{name}/mod.rs", scope.child_dir)), true)
    }

    /// Walk the items of one scope; the crate root only names modules and re-exports, which `scan` reads first.
    fn walk(&mut self, scope: &Scope, range: (usize, usize), texts: &(Vec<char>, Vec<char>)) -> Result<(), String> {
        let (source, text) = texts;
        for item in items(text, range.0, range.1) {
            if cfg_test(text, &item.attrs) {
                continue;
            }
            match (module_decl(text, &item), item.body) {
                (Some(name), None) => {
                    let child = self.child(scope, source, &item, &name);
                    let loaded = self.load(&child.file)?;
                    self.walk(&child, (0, loaded.1.len()), &loaded)?;
                }
                (Some(name), Some(body)) => self.walk(&inline(scope, &name), body, texts)?,
                (None, _) if scope.module.is_empty() => {}
                (None, _) => self.record(scope, &paths(text, item.start, item.end)),
            }
        }
        Ok(())
    }

    fn root_item(&mut self, text: &[char], item: &Item) {
        let header = words(text, item.start, item.end);
        let Some(at_use) = header.iter().position(|w| w == "use") else {
            return;
        };
        if header[..at_use]
            .iter()
            .any(|w| !["pub", "crate", "super", "in"].contains(&w.as_str()))
        {
            return;
        }
        let from = text[item.start..item.end]
            .iter()
            .collect::<String>()
            .find("use")
            .map_or(item.end, |n| item.start + n + 3);
        let mut out = Vec::new();
        tree(text, from, item.end, &[], &mut out);
        for (mut path, alias) in out {
            if path.first().is_some_and(|s| s == "crate") {
                path.remove(0);
            }
            if let Some(name) = alias.or_else(|| path.last().cloned()) {
                self.aliases.insert(name, path);
            }
        }
    }

    fn record(&mut self, scope: &Scope, found: &[Vec<String>]) {
        for path in found {
            let supers = path.iter().take_while(|s| *s == "super").count();
            let rest: &[String] = match path.first().map(String::as_str) {
                Some("crate") => &path[1..],
                Some("super") if supers == scope.module.len() => &path[supers..],
                _ => continue,
            };
            let Some(first) = rest.first() else { continue };
            let resolved: Vec<String> = match self.aliases.get(first) {
                Some(target) if !self.scan.modules.contains(first) => {
                    target.iter().chain(&rest[1..]).cloned().collect()
                }
                _ => rest.to_vec(),
            };
            let (Some(to), Some(from)) = (resolved.first(), scope.module.first()) else {
                continue;
            };
            if to == from || !self.scan.modules.contains(to) {
                continue;
            }
            let mut item = vec![to.clone()];
            for segment in resolved[1..].iter().filter(|s| *s != "self") {
                item.push(segment.clone());
                if segment.starts_with(char::is_uppercase) {
                    break;
                }
            }
            self.scan.references.insert(Reference {
                from: from.clone(),
                to: to.clone(),
                item: item.join("::"),
                file: scope.file.clone(),
            });
        }
    }
}

/// Scan a crate from its root file (`src/lib.rs`).
pub fn scan(root: &str, read: &mut Read) -> Result<Scan, String> {
    let mut walker = Walker {
        read,
        scan: Scan::default(),
        aliases: BTreeMap::new(),
    };
    let texts = walker.load(root)?;
    let scope = file_scope(Vec::new(), root.to_string(), true);
    // The root first, for every module name and re-export, then each module.
    for item in items(&texts.1, 0, texts.1.len()) {
        match module_decl(&texts.1, &item) {
            Some(name) if !cfg_test(&texts.1, &item.attrs) => {
                walker.scan.modules.insert(name);
            }
            None if !cfg_test(&texts.1, &item.attrs) => walker.root_item(&texts.1, &item),
            _ => {}
        }
    }
    walker.walk(&scope, (0, texts.1.len()), &texts)?;
    Ok(walker.scan)
}

fn inline(scope: &Scope, name: &str) -> Scope {
    let dir = format!("{}/{name}", scope.child_dir);
    Scope {
        module: scope.module.iter().cloned().chain([name.to_string()]).collect(),
        file: scope.file.clone(),
        attr_dir: dir.clone(),
        child_dir: dir,
    }
}
