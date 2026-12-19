//! Earlier releases listed their own default screen pack as a download in
//! `[screen]`. Each release ships its default pack, so the entry only names
//! an old release's asset, which a later release deletes. An update drops
//! those `[[screen.packs]]` entries. Every other byte, comments and order
//! included, is kept: the edit removes whole blocks of lines and is checked
//! against the parsed configuration before it is written.
use std::path::Path;

use echo_boot::{Result, layout};

use super::super::files::{self, CORE, Files, open_dir, read_at, read_text};
use super::CONFIG_LIMIT;

const STAGED: &str = "packs-config";
const RELEASES: &str = "https://github.com/portpowered/portos-echo/releases/download/v"; // lint-rules: allow-literal release URL prefix, matched as text only, never fetched
const HEADER: &str = "[[screen.packs]]";

/// A release's own default pack: `<RELEASES><tag>/default-<version>.screenpack.tar.gz`.
fn bundled(url: &str) -> bool {
    let Some((tag, asset)) = url.strip_prefix(RELEASES).and_then(|rest| rest.split_once('/')) else {
        return false;
    };
    let version = asset
        .strip_prefix("default-")
        .and_then(|asset| asset.strip_suffix(".screenpack.tar.gz"));
    !tag.is_empty() && version.is_some_and(|version| !version.is_empty() && !version.contains('/'))
}

/// A table header, without its comment and spaces, or `None` for other lines.
fn header(line: &str) -> Option<String> {
    let line = line.trim_start();
    line.starts_with('[').then(|| {
        let key = line.split('#').next().unwrap_or_default();
        key.chars().filter(|c| !c.is_whitespace()).collect()
    })
}

/// Lines of the `[[screen.packs]]` blocks whose url is a bundled default,
/// from the header through the block's last line that is neither blank nor a
/// comment. Comments and blank lines after it belong to what follows.
fn removed(lines: &[&str]) -> Vec<bool> {
    let mut drop = vec![false; lines.len()];
    let starts: Vec<_> = (0..lines.len()).filter(|&i| header(lines[i]).is_some()).collect();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(lines.len());
        if header(lines[start]).as_deref() != Some(HEADER) {
            continue;
        }
        let body: toml::Table = match lines[start + 1..end].concat().parse() {
            Ok(body) => body,
            Err(_) => continue,
        };
        if !body.get("url").and_then(toml::Value::as_str).is_some_and(bundled) {
            continue;
        }
        let last = (start..end)
            .rev()
            .find(|&i| {
                let line = lines[i].trim();
                !line.is_empty() && !line.starts_with('#')
            })
            .unwrap_or(start);
        drop[start..=last].fill(true);
    }
    drop
}

/// `table` without bundled default packs, and without the `packs` key or
/// `screen` table that leaves empty.
fn expected(mut table: toml::Table) -> toml::Table {
    if let Some(screen) = table.get_mut("screen").and_then(toml::Value::as_table_mut) {
        if let Some(packs) = screen.get_mut("packs").and_then(toml::Value::as_array_mut) {
            packs.retain(|pack| !pack.get("url").and_then(toml::Value::as_str).is_some_and(bundled));
            if packs.is_empty() {
                screen.remove("packs");
            }
        }
        if screen.is_empty() {
            table.remove("screen");
        }
    }
    table
}

/// The configuration without bundled default packs, or `None` when it has
/// none, does not parse, or would not equal the parsed original without them.
pub(in crate::install) fn without_bundled(text: &str) -> Option<String> {
    let original: toml::Table = text.parse().ok()?;
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let drop = removed(&lines);
    if !drop.contains(&true) {
        return None;
    }
    let out: String = lines
        .iter()
        .zip(&drop)
        .filter(|(_, drop)| !**drop)
        .map(|(line, _)| *line)
        .collect();
    let pruned: toml::Table = out.parse().ok()?;
    if expected(pruned) != expected(original) {
        return None;
    }
    echo_config::BridgeConfig::from_toml_str(&out).ok()?;
    Some(out)
}

/// Drop the entries from the installed `private/bridge.toml`, staged in
/// `work` and renamed into place. Returns whether the file changed.
pub(in crate::install) fn prune(files: &Files<'_>, private: &Path, work: &Path) -> Result<bool> {
    let text = read_text(read_at(&open_dir(private)?, Path::new(layout::CONFIG))?, CONFIG_LIMIT)?;
    let Some(updated) = without_bundled(&text) else {
        return Ok(false);
    };
    let staged = work.join(STAGED);
    files::remove(&staged)?;
    files.write(&staged, updated.as_bytes(), CORE, 0o600)?;
    files::rename(&staged, &private.join(layout::CONFIG))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{bundled, without_bundled};

    const ECHO: &str = include_str!("../../../../../examples/bridge.echo.toml");
    const OLD: &str = "https://github.com/portpowered/portos-echo/releases/download/v0.0.0-cronos.3/default-0.0.0-cronos.3.screenpack.tar.gz"; // lint-rules: allow-literal pack URL fixture, parsed only, never fetched
    const GALLERY: &str =
        "https://github.com/portpowered/portos-echo/releases/download/v0.2.0/redhair-0.1.5.screenpack.tar.gz"; // lint-rules: allow-literal pack URL fixture, parsed only, never fetched

    fn pack(url: &str, note: &str) -> String {
        format!(
            "[[screen.packs]]{note}\nurl = \"{url}\"\nsha256 = \"{}\"\n",
            "a".repeat(64)
        )
    }

    /// The Echo example with packs listed as an installed config lists them.
    fn installed(packs: &str) -> String {
        ECHO.replacen("packs = []\n", packs, 1)
    }

    #[test]
    fn bundled_defaults_go_and_every_other_byte_stays() {
        let old = pack(OLD, "");
        let kept = pack(GALLERY, "");
        let spaced = pack(&OLD.replace("cronos.3", "0.1.0"), " # seeded");
        let text = installed(&format!("{old}# owner note\n{kept}\n{spaced}  # trailing\n"));
        let out = without_bundled(&text).unwrap();

        assert_eq!(out, installed(&format!("# owner note\n{kept}\n  # trailing\n")));
        let config = echo_config::BridgeConfig::from_toml_str(&out).unwrap();
        assert_eq!(
            config
                .screen
                .packs
                .iter()
                .map(|pack| pack.url.as_str())
                .collect::<Vec<_>>(),
            [GALLERY]
        );
        assert_eq!(without_bundled(&out), None, "a second run changes nothing");
    }

    #[test]
    fn only_a_release_default_pack_matches() {
        assert!(bundled(OLD));
        for url in [
            GALLERY,
            "https://github.com/portpowered/portos-echo/releases/download/v1/default-.screenpack.tar.gz", // lint-rules: allow-literal non-matching URL fixture, parsed only
            "https://github.com/portpowered/portos-echo/releases/download/v1/x/default-1.screenpack.tar.gz", // lint-rules: allow-literal non-matching URL fixture, parsed only
            "https://github.com/portpowered/portos-echo/releases/download/1/default-1.screenpack.tar.gz", // lint-rules: allow-literal non-matching URL fixture, parsed only
            "https://github.com/other/portos-echo/releases/download/v1/default-1.screenpack.tar.gz", // lint-rules: allow-literal non-matching URL fixture, parsed only
            "https://example.com/default-1.screenpack.tar.gz", // lint-rules: allow-literal non-matching URL fixture, parsed only
        ] {
            assert!(!bundled(url), "{url}");
        }
        assert_eq!(without_bundled(&installed(&pack(GALLERY, ""))), None);
        assert_eq!(without_bundled(ECHO), None);
        assert_eq!(without_bundled("not = [toml"), None);
    }

    /// A line inside a multi-line string that only looks like a header would
    /// make the line edit change the string: the parsed check refuses it.
    #[test]
    fn an_edit_that_would_change_a_value_is_refused() {
        let fake = format!("device_name = '''\n{}[end]'''\n", pack(OLD, ""));
        let text = ECHO.replacen("# device_name = \"Echo Show\"\n", &fake, 1);
        assert_ne!(text, ECHO);
        assert!(text.parse::<toml::Table>().is_ok());
        assert_eq!(without_bundled(&text), None);
    }
}
