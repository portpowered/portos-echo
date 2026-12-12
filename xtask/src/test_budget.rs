//! Unit-test seconds per workspace crate, summed from nextest's `JUnit` report, against the caps in
//! crate-budgets.toml (docs/adr/0055-crate-budgets.md). Prints the table every run, and appends it to the
//! GitHub job summary when there is one. A crate over its cap has its tests run once more, and fails only
//! if it is over again.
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

/// One crate over its cap: its name, its test seconds and its cap.
pub type Over = (String, f64, f64);

/// The Markdown table, largest first, the crates over their caps in the same order, and one line per
/// `[test_seconds]` entry that names no crate in the report.
pub fn report(sums: &BTreeMap<String, (f64, usize)>, caps: &Caps) -> (String, Vec<Over>, Vec<String>) {
    let mut rows: Vec<_> = sums.iter().collect();
    rows.sort_by(|a, b| b.1.0.total_cmp(&a.1.0).then(a.0.cmp(b.0)));
    let mut table = String::from("| Crate | Tests | Test seconds | Cap |\n| --- | ---: | ---: | ---: |\n");
    let mut over = Vec::new();
    for (name, (time, count)) in rows {
        let cap = caps.crates.get(name).copied().unwrap_or(caps.default);
        let mark = if *time > cap { " over" } else { "" };
        let _ = writeln!(table, "| {name} | {count} | {time:.1} | {cap:.0}{mark} |");
        if *time > cap {
            over.push((name.clone(), *time, cap));
        }
    }
    let stale = caps
        .crates
        .keys()
        .filter(|name| !sums.contains_key(*name))
        .map(|name| format!("test-budget: {CONFIG} test_seconds.{name} names no crate in the report; remove it"))
        .collect();
    (table, over, stale)
}

/// What one gate run found: lines to print, and the lines that fail it.
#[derive(Debug, Default, PartialEq)]
pub struct Verdict {
    pub notes: Vec<String>,
    pub failures: Vec<String>,
}

/// Checks the report of a nextest run that exited with `nextest_status`. One shared stall on a runner
/// slows many tests of a crate at once and is counted once per test, so a crate over its cap has its
/// tests run once more through `rerun`, which returns that run's report, and fails only if it is over
/// again. A failed nextest run may have stopped early, so its report is neither re-run nor checked for
/// stale entries; that run fails anyway.
pub fn verdict(
    junit: &str,
    nextest_status: i32,
    caps: &Caps,
    rerun: impl FnOnce(&[&str]) -> Result<String, String>,
) -> Result<Verdict, String> {
    let (_, over, stale) = report(&sums(junit)?, caps);
    let mut verdict = Verdict::default();
    if nextest_status != 0 {
        verdict.notes.push(format!(
            "test-budget: nextest exited {nextest_status}, so its report may be partial; \
             stale entries are not checked and no crate is re-run"
        ));
        verdict.failures.extend(over.iter().map(|(name, time, cap)| {
            format!("test-budget: {name} tests took {time:.1} s, over its cap of {cap:.0} s in {CONFIG}")
        }));
        return Ok(verdict);
    }
    verdict.failures.extend(stale);
    if over.is_empty() {
        return Ok(verdict);
    }
    for (name, time, cap) in &over {
        verdict.notes.push(format!(
            "test-budget: {name} tests took {time:.1} s, over its cap of {cap:.0} s in {CONFIG}; \
             re-running them once to tell a shared stall from real growth"
        ));
    }
    let names: Vec<&str> = over.iter().map(|(name, _, _)| name.as_str()).collect();
    let again = sums(&rerun(&names)?)?;
    for (name, time, cap) in over {
        match again.get(&name) {
            None => verdict
                .failures
                .push(format!("test-budget: the re-run's report has no tests for {name}")),
            Some((second, _)) if *second > cap => verdict.failures.push(format!(
                "test-budget: {name} tests took {time:.1} s, and {second:.1} s on the re-run, over its cap of \
                 {cap:.0} s in {CONFIG}; make them cheaper (fake clocks, smaller tests) or split the crate"
            )),
            Some((second, _)) => verdict.notes.push(format!(
                "test-budget: {name} tests took {second:.1} s on the re-run, within its cap of {cap:.0} s: \
                 the first run's {time:.1} s was a one-off stall, so {name} passes"
            )),
        }
    }
    Ok(verdict)
}

/// Runs `command`, the first run's nextest command without its partition, again for `crates` only. The
/// whole workspace stays selected, so the features and the build are the first run's. The re-run's
/// report is kept beside the first as `junit-rerun.xml`; the first stays at `junit_path`.
fn rerun(junit_path: &str, command: &[String], crates: &[&str]) -> Result<String, String> {
    let filter = crates
        .iter()
        .map(|name| format!("package(={name})"))
        .collect::<Vec<_>>()
        .join(" | ");
    let (program, args) = command
        .split_first()
        .ok_or("test-budget: no nextest command to re-run")?;
    println!("test-budget: re-running: {} -E '{filter}'", command.join(" "));
    let first = std::fs::read(junit_path).map_err(|e| format!("cannot read {junit_path}: {e}"))?;
    let status = std::process::Command::new(program)
        .args(args)
        .args(["-E", &filter])
        .status()
        .map_err(|e| format!("test-budget: cannot start {program}: {e}"))?;
    let path = std::path::Path::new(junit_path);
    let kept = path.with_file_name("junit-rerun.xml");
    let report = std::fs::read_to_string(path).map_err(|e| format!("cannot read the re-run's {junit_path}: {e}"));
    std::fs::rename(path, &kept)
        .and_then(|()| std::fs::write(path, first))
        .map_err(|e| format!("cannot keep the re-run's report as {}: {e}", kept.display()))?;
    if !status.success() {
        return Err(format!(
            "test-budget: the re-run of {} failed: nextest {status}",
            crates.join(", ")
        ));
    }
    report
}

/// `cargo xtask test-budget <junit-path> <nextest-status> <nextest command...>`.
pub fn run(junit_path: &str, nextest_status: &str, command: &[String]) -> Result<(), String> {
    let nextest_status = nextest_status
        .parse::<i32>()
        .map_err(|_| format!("test-budget: nextest status {nextest_status} is not a number"))?;
    let junit = std::fs::read_to_string(junit_path).map_err(|e| format!("cannot read {junit_path}: {e}"))?;
    let config = std::fs::read_to_string(CONFIG).map_err(|e| format!("cannot read {CONFIG}: {e}"))?;
    let caps = caps(&config)?;
    let (table, _, _) = report(&sums(&junit)?, &caps);
    println!("{table}");
    let verdict = verdict(&junit, nextest_status, &caps, |crates| {
        rerun(junit_path, command, crates)
    })?;
    for note in &verdict.notes {
        println!("{note}");
    }
    if let Ok(summary) = std::env::var("GITHUB_STEP_SUMMARY") {
        let mut text = format!("### Unit-test seconds per crate\n\n{table}\n");
        for line in verdict.notes.iter().chain(&verdict.failures) {
            let _ = writeln!(text, "- {line}");
        }
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(summary)
            .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
    }
    if verdict.failures.is_empty() {
        Ok(())
    } else {
        Err(verdict.failures.join("\n"))
    }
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
        let (table, over, stale) = report(&sums(JUNIT).unwrap(), &caps);
        assert_eq!(
            table,
            "| Crate | Tests | Test seconds | Cap |\n| --- | ---: | ---: | ---: |\n\
             | echo-a | 2 | 3.8 | 3 over |\n| echo-b | 2 | 0.5 | 0 over |\n"
        );
        assert_eq!(
            over,
            vec![("echo-a".to_string(), 3.75, 3.0), ("echo-b".to_string(), 0.5, 0.25)]
        );
        assert_eq!(
            stale,
            vec!["test-budget: crate-budgets.toml test_seconds.echo-gone names no crate in the report; remove it"]
        );
        let (_, over, stale) = report(
            &sums(JUNIT).unwrap(),
            &super::caps("[test_seconds]\ndefault = 4\n").unwrap(),
        );
        assert_eq!((over.len(), stale.len()), (0, 0));
    }

    /// A re-run that answers with `junit` and records the crates it was asked for.
    fn rerun_answering<'a>(
        junit: &'a str,
        asked: &'a mut Vec<String>,
    ) -> impl FnOnce(&[&str]) -> Result<String, String> + 'a {
        move |crates| {
            asked.extend(crates.iter().map(ToString::to_string));
            Ok(junit.to_string())
        }
    }

    const CAP_3: &str = "[test_seconds]\ndefault = 3\n";

    #[test]
    fn a_crate_over_then_under_on_its_rerun_passes() {
        let mut asked = Vec::new();
        let rerun = rerun_answering(r#"<testcase classname="echo-a" time="1.3"/>"#, &mut asked);
        let got = verdict(JUNIT, 0, &caps(CAP_3).unwrap(), rerun).unwrap();
        assert_eq!(asked, ["echo-a"]);
        assert_eq!(got.failures, Vec::<String>::new());
        assert_eq!(
            got.notes,
            [
                "test-budget: echo-a tests took 3.8 s, over its cap of 3 s in crate-budgets.toml; \
                 re-running them once to tell a shared stall from real growth",
                "test-budget: echo-a tests took 1.3 s on the re-run, within its cap of 3 s: \
                 the first run's 3.8 s was a one-off stall, so echo-a passes",
            ]
        );
    }

    #[test]
    fn a_crate_over_on_both_runs_fails_with_both_measurements() {
        let mut asked = Vec::new();
        let rerun = rerun_answering(r#"<testcase classname="echo-a::t3" time="3.5"/>"#, &mut asked);
        let got = verdict(JUNIT, 0, &caps(CAP_3).unwrap(), rerun).unwrap();
        assert_eq!(asked, ["echo-a"]);
        assert_eq!(
            got.failures,
            [
                "test-budget: echo-a tests took 3.8 s, and 3.5 s on the re-run, over its cap of 3 s in \
              crate-budgets.toml; make them cheaper (fake clocks, smaller tests) or split the crate"
            ]
        );
        let rerun = rerun_answering(r#"<testcase classname="echo-b" time="0"/>"#, &mut asked);
        let got = verdict(JUNIT, 0, &caps(CAP_3).unwrap(), rerun).unwrap();
        assert_eq!(
            got.failures,
            ["test-budget: the re-run's report has no tests for echo-a"]
        );
        let failed = verdict(JUNIT, 0, &caps(CAP_3).unwrap(), |_| Err("re-run failed".to_string()));
        assert_eq!(failed, Err("re-run failed".to_string()));
    }

    #[test]
    fn a_crate_within_its_cap_is_not_rerun() {
        let mut asked = Vec::new();
        let rerun = rerun_answering("", &mut asked);
        let got = verdict(JUNIT, 0, &caps("[test_seconds]\ndefault = 4\n").unwrap(), rerun).unwrap();
        assert_eq!((asked.len(), got), (0, Verdict::default()));
    }

    #[test]
    fn a_failed_nextest_run_is_not_rerun_and_names_no_stale_entry() {
        let mut asked = Vec::new();
        let rerun = rerun_answering("", &mut asked);
        let caps = caps("[test_seconds]\ndefault = 3\necho-gone = 9\n").unwrap();
        let got = verdict(JUNIT, 100, &caps, rerun).unwrap();
        assert_eq!(asked.len(), 0);
        assert_eq!(
            got.failures,
            ["test-budget: echo-a tests took 3.8 s, over its cap of 3 s in crate-budgets.toml"]
        );
        assert_eq!(
            got.notes,
            ["test-budget: nextest exited 100, so its report may be partial; \
              stale entries are not checked and no crate is re-run"]
        );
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
