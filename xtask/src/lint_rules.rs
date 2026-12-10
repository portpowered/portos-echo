use std::collections::BTreeSet;
use std::fs;

mod identity;
mod literals;
mod network;
mod schema;
mod secret;
mod test_source;
mod tokens;
#[path = "vendor_license.rs"]
mod vendor_license;

pub(crate) fn has_syntax_token(source: &str, text: &str) -> bool {
    tokens::lex(source).iter().any(|token| token.text == text)
}

type Names = BTreeSet<String>;

pub fn run() -> Result<(), String> {
    let current = fs::read_to_string("Cargo.lock").map_err(|error| format!("Cargo.lock: {error}"))?;
    let current = package_names(&current)?;
    vendor_license::run()?;
    identity::run()?;
    secret::run()?;
    network::run()?;
    schema::run(&current)
}

// Read the package-name subset of Cargo-generated lockfiles, not arbitrary TOML.
// All package headers and names are checked so corrupt records cannot disappear.
fn package_names(lock: &str) -> Result<Names, String> {
    let mut names = Names::new();
    let mut in_package = false;
    let mut name = None;
    for (index, raw) in lock.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            if in_package {
                finish_package(&mut names, name.take())?;
            }
            if !line.ends_with(']') || (line.starts_with("[[") && !line.ends_with("]]")) {
                return Err(format!("Cargo.lock:{}: malformed table header", index + 1));
            }
            in_package = line == "[[package]]";
            if line.contains("package") && !in_package {
                return Err(format!("Cargo.lock:{}: malformed package header", index + 1));
            }
        } else if in_package && line.split('=').next().is_some_and(|key| key.trim() == "name") {
            let value = line.split_once('=').map_or_default(|(_, value)| value.trim());
            let parsed = value.strip_prefix('"').and_then(|value| value.strip_suffix('"'));
            let parsed = parsed
                .filter(|value| !value.is_empty() && value.chars().all(package_char))
                .ok_or_else(|| format!("Cargo.lock:{}: invalid package name", index + 1))?;
            if name.replace(parsed.to_owned()).is_some() {
                return Err(format!("Cargo.lock:{}: duplicate package name", index + 1));
            }
        }
    }
    if in_package {
        finish_package(&mut names, name)?;
    }
    Ok(names)
}

fn finish_package(names: &mut Names, name: Option<String>) -> Result<(), String> {
    names.insert(name.ok_or("Cargo.lock: package record missing name")?);
    Ok(())
}

fn package_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '-' || character == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(values: &[&str]) -> Names {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn duplicate_versions_are_one_name() {
        let current = package_names(
            "[[package]]\nname = \"alpha\"\nversion = \"2\"\n[[package]]\nname = \"alpha\"\nversion = \"3\"\n",
        )
        .unwrap();
        assert_eq!(current, names(&["alpha"]));
    }

    #[test]
    fn empty_lockfile_has_no_names() {
        assert_eq!(package_names("# empty\nversion = 4\n").unwrap(), Names::new());
    }

    #[test]
    fn cargo_generated_fields_are_not_packages() {
        let lock = "# Generated\r\nversion = 4\r\n[[package]]\r\nname = \"alpha\" # name\r\nversion = \"1.0\"\nsource = \"registry+url\"\nchecksum = \"abc\"\ndependencies = [\n \"beta\",\n]\n[metadata]\nname = \"metadata\"\n";
        assert_eq!(package_names(lock).unwrap(), names(&["alpha"]));
    }

    #[test]
    fn malformed_records_fail_closed() {
        for lock in [
            "[[package]]\nversion = \"1\"",
            "[[package]]\nname = beta",
            "[[package]]\nname = \"beta",
            "[[package]\nname = \"beta\"",
            "[package]\nname = \"beta\"",
            "[[package]]\nname = \"a\"\nname = \"b\"",
        ] {
            assert!(package_names(lock).is_err(), "accepted {lock}");
        }
    }

    #[test]
    fn names_are_distinct_and_sorted() {
        let current =
            package_names("[[package]]\nname = \"zeta\"\n[[package]]\nname = \"beta\"\n[[package]]\nname = \"zeta\"")
                .unwrap();
        assert_eq!(current, names(&["beta", "zeta"]));
    }
}
