//! Rust lines per workspace crate, its src and its tests apart, against the caps in crate-budgets.toml
//! (docs/adr/0055-crate-budgets.md). A crate is one compilation unit: its line count stands in for the time
//! its test build takes, which is too noisy on shared runners to gate directly.
use super::{Members, diagnostic, first_party};
use std::collections::BTreeMap;

pub const CONFIG: &str = "crate-budgets.toml";

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Lines {
    pub src: usize,
    pub tests: usize,
}

#[derive(Debug, PartialEq)]
pub struct Budgets {
    cap: Lines,
    // Crates already over a cap when it landed, at their count then. A count rises only by a pull
    // request's own net lines, with the reason in its body (ADR 0055).
    ratchet: BTreeMap<String, (Option<usize>, Option<usize>)>,
}

fn count_field(table: &toml::Value, key: &str, context: &str) -> Result<Option<usize>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_integer()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0)
            .map(Some)
            .ok_or(format!("{CONFIG}: {context}.{key} must be a positive integer")),
    }
}

pub fn parse(text: &str) -> Result<Budgets, String> {
    let value = toml::from_str::<toml::Value>(text).map_err(|_| format!("{CONFIG}: malformed TOML"))?;
    let lines = value
        .get("lines")
        .ok_or(format!("{CONFIG}: expected a [lines] table"))?;
    let required = |key| count_field(lines, key, "lines")?.ok_or(format!("{CONFIG}: lines.{key} is required"));
    let cap = Lines {
        src: required("src")?,
        tests: required("tests")?,
    };
    let mut ratchet = BTreeMap::new();
    if let Some(entries) = value.get("ratchet") {
        let entries = entries
            .as_table()
            .ok_or(format!("{CONFIG}: ratchet must be a table of crates"))?;
        for (name, entry) in entries {
            let context = format!("ratchet.{name}");
            ratchet.insert(
                name.clone(),
                (
                    count_field(entry, "src", &context)?,
                    count_field(entry, "tests", &context)?,
                ),
            );
        }
    }
    Ok(Budgets { cap, ratchet })
}

fn rust(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|ext| ext == "rs")
}

// A file marked as generated near its top is not counted, like vendored roots.
fn generated(bytes: &[u8]) -> bool {
    bytes
        .split(|&byte| byte == b'\n')
        .take(5)
        .any(|line| line.windows(10).any(|w| w == b"@generated"))
}

pub fn count<F>(members: &Members, paths: &[String], mut read: F) -> Result<BTreeMap<String, Lines>, String>
where
    F: FnMut(&str) -> Result<Vec<u8>, String>,
{
    let mut counts: BTreeMap<String, Lines> = members
        .iter()
        .filter(|(_, root)| first_party(&format!("{root}/")))
        .map(|(name, _)| (name.clone(), Lines::default()))
        .collect();
    for path in paths.iter().filter(|p| rust(p) && first_party(p)) {
        // The innermost crate root that holds the file owns it.
        let owner = members
            .iter()
            .filter_map(|(name, root)| Some((name, path.strip_prefix(&format!("{root}/"))?, root.len())))
            .max_by_key(|(_, _, depth)| *depth);
        let Some((name, rest, _)) = owner else { continue };
        let Some(lines) = counts.get_mut(name) else { continue };
        let bytes = read(path)?;
        if generated(&bytes) {
            continue;
        }
        let n = bytes.split_inclusive(|&byte| byte == b'\n').count();
        if rest.starts_with("tests/") {
            lines.tests += n;
        } else {
            lines.src += n;
        }
    }
    Ok(counts)
}

pub fn check(counts: &BTreeMap<String, Lines>, budgets: &Budgets, members: &Members) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, n) in counts {
        let manifest = format!("{}/Cargo.toml", members.get(name).map_or(name.as_str(), String::as_str));
        let (src, tests) = budgets.ratchet.get(name).copied().unwrap_or_default();
        for (part, count, cap, ratchet) in [
            ("src", n.src, budgets.cap.src, src),
            ("tests", n.tests, budgets.cap.tests, tests),
        ] {
            match ratchet {
                Some(limit) if limit <= cap => lines.push(diagnostic(
                    CONFIG,
                    "crate-lines",
                    &format!("ratchet.{name}.{part} = {limit} is within the cap of {cap}; remove it"),
                )),
                Some(limit) if count > limit => lines.push(diagnostic(
                    &manifest,
                    "crate-lines",
                    &format!(
                        "{name} {part} has {count} Rust lines, over its ratchet of {limit}; shrink it, or raise the \
                         entry by this PR's own net lines with the reason in its body (ADR 0055)"
                    ),
                )),
                None if count > cap => lines.push(diagnostic(
                    &manifest,
                    "crate-lines",
                    &format!("{name} {part} has {count} Rust lines, over the cap of {cap}; split the crate"),
                )),
                _ => {}
            }
        }
    }
    for name in budgets.ratchet.keys().filter(|name| !counts.contains_key(*name)) {
        lines.push(diagnostic(
            CONFIG,
            "crate-lines",
            &format!("ratchet.{name} names no workspace crate; remove it"),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members() -> Members {
        [
            ("echo-a", "crates/a"),
            ("echo-b", "crates/b"),
            ("echo-a-inner", "crates/a/inner"),
        ]
        .iter()
        .map(|(n, p)| (n.to_string(), p.to_string()))
        .collect()
    }

    fn budgets(text: &str) -> Budgets {
        parse(&format!("[lines]\nsrc = 10\ntests = 5\n{text}")).unwrap()
    }

    #[test]
    fn counts_split_src_from_tests_by_owner_and_skip_generated_and_other_files() {
        let paths: Vec<String> = [
            "crates/a/src/lib.rs",
            "crates/a/tests/t.rs",
            "crates/a/examples/e.rs",
            "crates/a/inner/src/lib.rs",
            "crates/a/src/gen.rs",
            "crates/a/README.md",
            "crates/bb/src/lib.rs",
            "factory/x.rs",
        ]
        .iter()
        .map(ToString::to_string)
        .collect();
        let got = count(&members(), &paths, |path| {
            Ok(match path {
                "crates/a/src/gen.rs" => b"// @generated by a tool\n\n\n".to_vec(),
                "crates/a/tests/t.rs" => b"a\r\nb\r\n".to_vec(),
                _ => b"one\ntwo\nthree".to_vec(),
            })
        })
        .unwrap();
        assert_eq!(got["echo-a"], Lines { src: 6, tests: 2 });
        assert_eq!(got["echo-a-inner"], Lines { src: 3, tests: 0 });
        assert_eq!(got["echo-b"], Lines::default());
    }

    #[test]
    fn caps_and_ratchets() {
        let counts: BTreeMap<_, _> = [
            ("echo-a".to_string(), Lines { src: 11, tests: 5 }),
            ("echo-b".to_string(), Lines { src: 30, tests: 6 }),
            ("echo-a-inner".to_string(), Lines { src: 20, tests: 0 }),
        ]
        .into();
        let got = check(
            &counts,
            &budgets(
                "[ratchet.echo-b]\nsrc = 30\ntests = 7\n[ratchet.echo-a-inner]\nsrc = 19\n[ratchet.echo-gone]\nsrc = 99\n",
            ),
            &members(),
        );
        assert_eq!(
            got,
            [
                "crates/a/Cargo.toml: crate-lines: echo-a src has 11 Rust lines, over the cap of 10; split the crate",
                "crates/a/inner/Cargo.toml: crate-lines: echo-a-inner src has 20 Rust lines, over its ratchet of 19; shrink it, or \
                 raise the entry by this PR's own net lines with the reason in its body (ADR 0055)",
                "crate-budgets.toml: crate-lines: ratchet.echo-gone names no workspace crate; remove it",
            ]
        );
        let within = check(&counts, &budgets("[ratchet.echo-a]\nsrc = 11\ntests = 5\n"), &members());
        assert!(within.contains(
            &"crate-budgets.toml: crate-lines: ratchet.echo-a.tests = 5 is within the cap of 5; remove it".to_string()
        ));
    }

    #[test]
    fn config_errors_name_the_field() {
        for (text, error) in [
            ("", "crate-budgets.toml: expected a [lines] table"),
            ("[lines]\nsrc = 1", "crate-budgets.toml: lines.tests is required"),
            (
                "[lines]\nsrc = 0\ntests = 1",
                "crate-budgets.toml: lines.src must be a positive integer",
            ),
            (
                "[lines]\nsrc = 1\ntests = 1\n[ratchet.x]\nsrc = 'a'",
                "crate-budgets.toml: ratchet.x.src must be a positive integer",
            ),
            ("[lines", "crate-budgets.toml: malformed TOML"),
        ] {
            assert_eq!(parse(text), Err(error.to_string()), "{text}");
        }
    }
}
