//! Resident memory each language's first sentence adds: `VmRSS` from
//! `/proc/self/status` before and after it (with its `RssAnon` heap and
//! `RssFile` mapped-table parts), then after every golden sentence. Prints
//! counts only.

use std::io::Write;

use echo_ruby::{Annotator, Builtin};

const SENTENCES: [(&str, &str); 4] = [
    ("ja", "今日は家で寿司を食べます"),
    ("zh", "我要去银行，然后走路回家"),
    ("ko", "안녕하세요, 같이 갈까요?"),
    ("zh-hant", "我要去銀行"),
];

/// `VmRSS`, `RssAnon` and `RssFile` in KiB.
fn resident() -> std::io::Result<[u64; 3]> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let field = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok())
            .ok_or_else(|| std::io::Error::other(format!("no {name}")))
    };
    Ok([field("VmRSS:")?, field("RssAnon:")?, field("RssFile:")?])
}

fn growth(before: [u64; 3], after: [u64; 3]) -> String {
    let [rss, anon, file] = [0, 1, 2].map(|i| after[i].saturating_sub(before[i]));
    format!(
        "VmRSS {} -> {} kB (+{rss} kB: RssAnon +{anon}, RssFile +{file})",
        before[0], after[0]
    )
}

fn main() -> std::io::Result<()> {
    let golden: Vec<&str> = include_str!("../tests/golden.json")
        .lines()
        .filter_map(|line| line.trim().strip_prefix("\"sentence\": \""))
        .filter_map(|rest| rest.strip_suffix("\","))
        .collect();
    let mut out = std::io::stdout().lock();
    let start = resident()?;
    writeln!(out, "start VmRSS={} kB", start[0])?;
    for (name, sentence) in SENTENCES {
        let before = resident()?;
        let (_, segments) = Builtin.annotate(sentence);
        let after = resident()?;
        writeln!(
            out,
            "{name} first sentence: segments={} {}",
            segments.len(),
            growth(before, after)
        )?;
    }
    let segments: usize = golden.iter().map(|sentence| Builtin.annotate(sentence).1.len()).sum();
    let end = resident()?;
    writeln!(
        out,
        "after {} golden sentences ({segments} segments): {}",
        golden.len(),
        growth(start, end)
    )
}
