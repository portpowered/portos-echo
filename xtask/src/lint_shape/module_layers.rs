//! Modules of a crate in layers, bottom first, from module-layers.toml (docs/adr/0056-echo-bridge-library-crates.md).
//! A top-level module may reference only modules in lower layers, so no two modules form a cycle. The upward
//! references a crate had when its layers were set are listed exactly, and the list only shrinks.
use super::diagnostic;
use super::module_scan::Scan;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub const CONFIG: &str = "module-layers.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    layers: Vec<Vec<String>>,
    #[serde(default)]
    upward: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Layers {
    layer: BTreeMap<String, usize>,
    upward: BTreeSet<String>,
}

pub fn parse(text: &str) -> Result<BTreeMap<String, Layers>, String> {
    let entries: BTreeMap<String, Entry> = toml::from_str(text).map_err(|e| format!("{CONFIG}: {}", e.message()))?;
    let mut crates = BTreeMap::new();
    for (name, entry) in entries {
        let mut layer = BTreeMap::new();
        for (index, modules) in entry.layers.iter().enumerate() {
            for module in modules {
                if layer.insert(module.clone(), index).is_some() {
                    return Err(format!("{CONFIG}: {name}: {module} is in more than one layer"));
                }
            }
        }
        let upward: BTreeSet<String> = entry.upward.iter().cloned().collect();
        if upward.len() != entry.upward.len() {
            return Err(format!("{CONFIG}: {name}: an upward entry is listed twice"));
        }
        crates.insert(name, Layers { layer, upward });
    }
    Ok(crates)
}

/// One upward reference, as `module.upward` lists it: `from -> to::item`.
fn entry(from: &str, item: &str) -> String {
    format!("{from} -> {item}")
}

pub fn check(name: &str, root: &str, layers: &Layers, scan: &Scan) -> Vec<String> {
    let mut lines = Vec::new();
    for module in scan.modules.iter().filter(|m| !layers.layer.contains_key(*m)) {
        lines.push(diagnostic(
            root,
            "module-layers",
            &format!("module {module} has no layer in {CONFIG}; add it to the layer it belongs in (ADR 0056)"),
        ));
    }
    for module in layers.layer.keys().filter(|m| !scan.modules.contains(*m)) {
        lines.push(diagnostic(
            CONFIG,
            "module-layers",
            &format!("{name}: {module} is not a module of the crate; remove it"),
        ));
    }
    let mut found = BTreeMap::new();
    for reference in &scan.references {
        let (Some(&from), Some(&to)) = (layers.layer.get(&reference.from), layers.layer.get(&reference.to)) else {
            continue;
        };
        if to >= from {
            found
                .entry(entry(&reference.from, &reference.item))
                .or_insert((&reference.file, from, to));
        }
    }
    for (key, (file, from, to)) in &found {
        if !layers.upward.contains(key) {
            lines.push(diagnostic(
                file,
                "module-layers",
                &format!(
                    "{key}: layer {from} uses layer {to}, but a module may use only lower layers; move the item down, \
                     split the module, or invert it with a port the lower layer owns (ADR 0056)"
                ),
            ));
        }
    }
    for key in layers.upward.iter().filter(|key| !found.contains_key(*key)) {
        lines.push(diagnostic(
            CONFIG,
            "module-layers",
            &format!("{name}: upward entry \"{key}\" no longer occurs; remove it"),
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::module_scan::{Reference, scan};
    use super::*;

    const LIB: &str = r#"//! Root.
pub use low::helper as aliased;
mod low;
#[path = "high/high.rs"]
pub(crate) mod high;
#[cfg(test)]
mod tests_only;
"#;
    const LOW: &str = r#"use crate::high::Upward;
// crate::high::InComment
const TEXT: &str = "crate::high::InString";
pub fn helper(_: char) -> char { '{' }
#[cfg(test)]
mod tests { use crate::high::TestOnly; }
"#;
    const HIGH: &str = r"use crate::{aliased, low::{self, helper as h}};
mod nested;
";
    const NESTED: &str = r"pub fn call() { super::super::low::helper('x'); crate::high::nested::call(); }
";

    fn files(path: &str) -> Result<Vec<u8>, String> {
        let text = match path {
            "c/src/lib.rs" => LIB,
            "c/src/low.rs" => LOW,
            "c/src/high/high.rs" => HIGH,
            "c/src/high/nested.rs" => NESTED,
            _ => return Err(format!("no {path}")),
        };
        Ok(text.as_bytes().to_vec())
    }

    fn reference(from: &str, item: &str, file: &str) -> Reference {
        Reference {
            from: from.into(),
            to: item.split("::").next().unwrap_or_default().into(),
            item: item.into(),
            file: file.into(),
        }
    }

    #[test]
    fn scan_follows_modules_and_skips_comments_literals_and_tests() {
        let scan = scan("c/src/lib.rs", &mut files);
        let expected = Scan {
            modules: ["high", "low"].map(String::from).into(),
            references: [
                reference("high", "low", "c/src/high/high.rs"),
                reference("high", "low::helper", "c/src/high/high.rs"),
                reference("high", "low::helper", "c/src/high/nested.rs"),
                reference("low", "high::Upward", "c/src/low.rs"),
            ]
            .into(),
        };
        assert_eq!(scan, Ok(expected));
    }

    #[test]
    fn layers_report_new_and_stale_upward_references() {
        let result = scan("c/src/lib.rs", &mut files);
        assert_eq!(result.as_ref().err(), None);
        let Ok(scan) = result else { return };
        let layers = |text: &str| parse(text).map(|mut crates| crates.remove("c"));
        let listed = layers("[c]\nlayers = [[\"low\"], [\"high\"]]\nupward = [\"low -> high::Upward\"]\n");
        assert_eq!(
            listed.map(|l| l.map(|l| check("c", "c/src/lib.rs", &l, &scan))),
            Ok(Some(vec![]))
        );
        let fresh = layers("[c]\nlayers = [[\"low\", \"high\", \"gone\"]]\nupward = [\"low -> high::Old\"]\n");
        let Ok(Some(fresh)) = fresh else {
            return assert!(fresh.is_ok());
        };
        assert_eq!(
            check("c", "c/src/lib.rs", &fresh, &scan),
            [
                "module-layers.toml: module-layers: c: gone is not a module of the crate; remove it",
                "c/src/high/high.rs: module-layers: high -> low: layer 0 uses layer 0, but a module may use only lower \
                 layers; move the item down, split the module, or invert it with a port the lower layer owns (ADR 0056)",
                "c/src/high/high.rs: module-layers: high -> low::helper: layer 0 uses layer 0, but a module may use only \
                 lower layers; move the item down, split the module, or invert it with a port the lower layer owns (ADR 0056)",
                "c/src/low.rs: module-layers: low -> high::Upward: layer 0 uses layer 0, but a module may use only lower \
                 layers; move the item down, split the module, or invert it with a port the lower layer owns (ADR 0056)",
                "module-layers.toml: module-layers: c: upward entry \"low -> high::Old\" no longer occurs; remove it",
            ]
        );
        let missing = parse("[c]\nlayers = [[\"low\"]]\n").map(|mut c| c.remove("c"));
        let Ok(Some(missing)) = missing else {
            return assert!(missing.is_ok());
        };
        assert_eq!(
            check("c", "c/src/lib.rs", &missing, &scan).first().map(String::as_str),
            Some(
                "c/src/lib.rs: module-layers: module high has no layer in module-layers.toml; add it to the layer it belongs in (ADR 0056)"
            )
        );
        assert_eq!(
            parse("[c]\nlayers = [[\"a\"], [\"a\"]]\n"),
            Err("module-layers.toml: c: a is in more than one layer".into())
        );
    }
}
