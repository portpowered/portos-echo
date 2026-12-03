//! Resident memory each language's first sentence adds: `VmRSS` from
//! `/proc/self/status` before and after it, then after every golden sentence.
//! Prints counts only.

use std::io::Write;

use echo_ruby::{Annotator, Builtin};

const SENTENCES: [(&str, &str); 4] = [
    ("ja", "今日は家で寿司を食べます"),
    ("zh", "我要去银行，然后走路回家"),
    ("ko", "안녕하세요, 같이 갈까요?"),
    ("zh-hant", "我要去銀行"),
];

fn vm_rss_kib() -> std::io::Result<u64> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let value = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.trim().trim_end_matches("kB").trim().parse().ok());
    value.ok_or_else(|| std::io::Error::other("no VmRSS"))
}

fn main() -> std::io::Result<()> {
    let golden: Vec<&str> = include_str!("../tests/golden.json")
        .lines()
        .filter_map(|line| line.trim().strip_prefix("\"sentence\": \""))
        .filter_map(|rest| rest.strip_suffix("\","))
        .collect();
    let mut out = std::io::stdout().lock();
    let start = vm_rss_kib()?;
    writeln!(out, "start VmRSS={start} kB")?;
    for (name, sentence) in SENTENCES {
        let before = vm_rss_kib()?;
        let (_, segments) = Builtin.annotate(sentence);
        let after = vm_rss_kib()?;
        writeln!(
            out,
            "{name} first sentence: segments={} VmRSS {before} -> {after} kB (+{} kB)",
            segments.len(),
            after.saturating_sub(before)
        )?;
    }
    let segments: usize = golden.iter().map(|sentence| Builtin.annotate(sentence).1.len()).sum();
    let end = vm_rss_kib()?;
    writeln!(
        out,
        "after {} golden sentences ({segments} segments): VmRSS={end} kB (+{} kB since start)",
        golden.len(),
        end.saturating_sub(start)
    )
}
