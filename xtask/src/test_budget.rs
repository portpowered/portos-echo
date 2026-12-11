//! Unit-test seconds per workspace crate, summed from nextest's `JUnit` report, against the caps in
//! crate-budgets.toml (docs/adr/0055-crate-budgets.md). Prints the table every run, and appends it to the
//! GitHub job summary when there is one.
use std::collections::BTreeMap;
use std::fmt::Write as _;

const CONFIG: &str = "crate-budgets.toml";

#[derive(Debug, PartialEq)]
pub struct Caps {
    default: f64,
    crates: BTreeMap<String, f64>,
}

fn seconds(value: &toml::Value, context: &str) -> Result<f64, String> {
    value
        .as_float()
        .or_else(|| value.as_integer().and_then(|n| u32::try_from(n).ok()).map(f64::from))
        .filter(|n| *n > 0.0)
        .ok_or(format!("{CONFIG}: {context} must be a positive number of seconds"))
}

pub fn caps(text: &str) -> Result<Caps, String> {
    let value = toml::from_str::<toml::Value>(text).map_err(|_| format!("{CONFIG}: malformed TOML"))?;
    let table = value
        .get("test_seconds")
        .and_then(toml::Value::as_table)
        .ok_or(format!("{CONFIG}: expected a [test_seconds] table"))?;
    let mut caps = Caps {
        default: seconds(
            table
                .get("default")
                .ok_or(format!("{CONFIG}: test_seconds.default is required"))?,
            "test_seconds.default",
        )?,
        crates: BTreeMap::new(),
    };
    for (name, value) in table.iter().filter(|(name, _)| *name != "default") {
        caps.crates
            .insert(name.clone(), seconds(value, &format!("test_seconds.{name}"))?);
    }
    Ok(caps)
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

/// Seconds and test count per crate. nextest names each test's binary `<crate>` or `<crate>::<binary>` in
/// `classname`.
pub fn sums(junit: &str) -> Result<BTreeMap<String, (f64, usize)>, String> {
    let mut sums = BTreeMap::<String, (f64, usize)>::new();
    for tag in junit.split("<testcase").skip(1) {
        let tag = &tag[..tag.find('>').ok_or("junit: unterminated testcase")?];
        let binary = attribute(tag, "classname").ok_or("junit: testcase without classname")?;
        let time = attribute(tag, "time")
            .and_then(|t| t.parse::<f64>().ok())
            .ok_or("junit: testcase without a time")?;
        let entry = sums
            .entry(binary.split("::").next().unwrap_or(binary).to_string())
            .or_default();
        entry.0 += time;
        entry.1 += 1;
    }
    Ok(sums)
}

/// The Markdown table, largest first, and one line per crate over its cap.
pub fn report(sums: &BTreeMap<String, (f64, usize)>, caps: &Caps) -> (String, Vec<String>) {
    let mut rows: Vec<_> = sums.iter().collect();
    rows.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(b.0)));
    let mut table = String::from("| Crate | Tests | Test seconds | Cap |\n| --- | ---: | ---: | ---: |\n");
    let mut over = Vec::new();
    for (name, (time, count)) in rows {
        let cap = caps.crates.get(name).copied().unwrap_or(caps.default);
        let mark = if *time > cap { " over" } else { "" };
        let _ = writeln!(table, "| {name} | {count} | {time:.1} | {cap:.0}{mark} |");
        if *time > cap {
            over.push(format!(
                "test-budget: {name} tests took {time:.1} s, over its cap of {cap:.0} s in {CONFIG}; \
                 make them cheaper (fake clocks, smaller tests) or split the crate"
            ));
        }
    }
    for name in caps.crates.keys().filter(|name| !sums.contains_key(*name)) {
        over.push(format!(
            "test-budget: {CONFIG} test_seconds.{name} names no crate in the report; remove it"
        ));
    }
    (table, over)
}

pub fn run(junit_path: &str) -> Result<(), String> {
    let junit = std::fs::read_to_string(junit_path).map_err(|e| format!("cannot read {junit_path}: {e}"))?;
    let config = std::fs::read_to_string(CONFIG).map_err(|e| format!("cannot read {CONFIG}: {e}"))?;
    let (table, over) = report(&sums(&junit)?, &caps(&config)?);
    println!("{table}");
    if let Ok(summary) = std::env::var("GITHUB_STEP_SUMMARY") {
        let text = format!("### Unit-test seconds per crate\n\n{table}\n");
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(summary)
            .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
    }
    if over.is_empty() { Ok(()) } else { Err(over.join("\n")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUNIT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="4">
<testsuite name="echo-a" tests="1"><testcase name="x::y" classname="echo-a" timestamp="t" time="1.5">
</testcase></testsuite>
<testsuite name="echo-a::t3"><testcase name="z" classname="echo-a::t3" time="2.25"/></testsuite>
<testsuite name="echo-b::bin/echo-b"><testcase name="w &quot;q&quot;" classname="echo-b::bin/echo-b" time="0.5"/>
<testcase classname="echo-b::bin/echo-b" name="v" time="0"/></testsuite>
</testsuites>"#;

    #[test]
    fn sums_per_crate_across_binaries() {
        let got = sums(JUNIT).unwrap();
        assert_eq!(got["echo-a"], (3.75, 2));
        assert_eq!(got["echo-b"], (0.5, 2));
        assert_eq!(got.len(), 2);
        assert!(sums("<testcase classname=\"a\">").is_err());
        assert!(sums("<testcase time=\"1\">").is_err());
    }

    #[test]
    fn table_is_largest_first_and_caps_fail_by_crate() {
        let caps = caps("[test_seconds]\ndefault = 3\necho-b = 0.25\necho-gone = 9\n").unwrap();
        let (table, over) = report(&sums(JUNIT).unwrap(), &caps);
        assert_eq!(
            table,
            "| Crate | Tests | Test seconds | Cap |\n| --- | ---: | ---: | ---: |\n\
             | echo-a | 2 | 3.8 | 3 over |\n| echo-b | 2 | 0.5 | 0 over |\n"
        );
        assert_eq!(over.len(), 3);
        assert!(over[0].starts_with("test-budget: echo-a tests took 3.8 s, over its cap of 3 s"));
        assert_eq!(
            over[2],
            "test-budget: crate-budgets.toml test_seconds.echo-gone names no crate in the report; remove it"
        );
        let (_, over) = report(
            &sums(JUNIT).unwrap(),
            &super::caps("[test_seconds]\ndefault = 4\n").unwrap(),
        );
        assert_eq!(over, Vec::<String>::new());
    }

    #[test]
    fn config_errors_name_the_field() {
        for (text, error) in [
            ("", "crate-budgets.toml: expected a [test_seconds] table"),
            (
                "[test_seconds]\necho-a = 1",
                "crate-budgets.toml: test_seconds.default is required",
            ),
            (
                "[test_seconds]\ndefault = 0",
                "crate-budgets.toml: test_seconds.default must be a positive number of seconds",
            ),
            (
                "[test_seconds]\ndefault = 1\necho-a = 'x'",
                "crate-budgets.toml: test_seconds.echo-a must be a positive number of seconds",
            ),
        ] {
            assert_eq!(caps(text), Err(error.to_string()), "{text}");
        }
    }
}
