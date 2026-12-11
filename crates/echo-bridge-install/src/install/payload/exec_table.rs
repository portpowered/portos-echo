//! Codex's shell and file tools are on by default (B2, ADR 0049). An install
//! or update adds `[codex.exec]` to an installed configuration that has no
//! such table. The owner's text is kept byte for byte: the table is appended,
//! never merged, and a present table, even `enabled = false`, is left alone.
use std::path::Path;

use echo_boot::{Result, layout};

use super::super::files::{self, CORE, Files, open_dir, read_at, read_text};
use super::CONFIG_LIMIT;

const STAGED: &str = "exec-config";

/// The configuration with the table appended, or `None` when it already has
/// one, is not the installed layout's, or would not load with the table.
pub(in crate::install) fn with_exec(text: &str) -> Option<String> {
    let table: toml::Table = text.parse().ok()?;
    let codex = table.get("codex")?.as_table()?;
    let home = table.get("home")?.as_table()?.get("dir")?.as_str()?;
    if codex.contains_key("exec") || Path::new(home) != Path::new(layout::ROOT).join(layout::HOME) {
        return None;
    }
    let separator = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let out = format!(
        "{text}{separator}\n# Codex's shell and file tools (ADR 0049), added by echo-bridge install.\n\
         # Set enabled = false here to keep them off.\n\
         [codex.exec]\n\
         listen = \"127.0.0.1:16910\"\n\
         token_file = \"{root}/{private}/exec-token.txt\"\n\
         workspace = \"{root}/{home}/workspace\"\n",
        root = layout::ROOT,
        private = layout::PRIVATE,
        home = layout::HOME,
    );
    let config = echo_config::BridgeConfig::from_toml_str(&out).ok()?;
    config.codex.exec.is_some().then_some(out)
}

/// Add the table to the installed `private/bridge.toml`, staged in `work` and
/// renamed into place. Returns whether the file changed.
pub(in crate::install) fn enable(files: &Files<'_>, private: &Path, work: &Path) -> Result<bool> {
    let text = read_text(read_at(&open_dir(private)?, Path::new(layout::CONFIG))?, CONFIG_LIMIT)?;
    let Some(updated) = with_exec(&text) else {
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
    use super::with_exec;

    const ECHO: &str = include_str!("../../../../../examples/bridge.echo.toml");

    /// The Echo example as an older install wrote it: native paths, no table.
    fn installed() -> String {
        let (before, rest) = ECHO.split_once("[codex.exec]\n").unwrap();
        let (_, after) = rest.split_once("\n\n").unwrap();
        let text = format!("{before}{after}");
        super::super::migrate_config(&text).unwrap()
    }

    #[test]
    fn the_table_is_appended_once_and_the_owner_text_is_kept() {
        let original = format!("# owner note\n{}", installed()).replace("wake_earcon = true", "wake_earcon = false");
        let once = with_exec(&original).unwrap();
        assert_eq!(
            once.strip_prefix(original.as_str())
                .map(|tail| tail.contains("[codex.exec]")),
            Some(true)
        );
        let config = echo_config::BridgeConfig::from_toml_str(&once).unwrap();
        let exec = config.codex.exec.unwrap();
        assert_eq!(
            (exec.listen.to_string(), exec.token_file, exec.workspace),
            (
                "127.0.0.1:16910".to_owned(),
                "/data/local/echo/private/exec-token.txt".into(),
                "/data/local/echo/home/workspace".into()
            )
        );
        assert!(!config.wake_earcon, "the owner's other keys are untouched");
        assert_eq!(with_exec(&once), None, "a second run changes nothing");
    }

    #[test]
    fn a_handback_to_the_legacy_layout_drops_the_table() {
        let on = with_exec(&installed()).unwrap();
        let legacy = super::super::map_config(&on, echo_boot::layout::ROOT, super::super::LEGACY).unwrap();
        let config = echo_config::BridgeConfig::from_toml_str(&legacy).unwrap();
        assert_eq!(config.codex.exec, None);
        assert_eq!(
            config.home.map(|home| home.dir),
            Some("/data/local/echo-bridge/home".into())
        );
    }

    #[test]
    fn a_present_table_or_another_layout_is_left_alone() {
        let installed = installed();
        let off = format!("{installed}\n[codex.exec]\nenabled = false\n");
        assert_eq!(echo_config::BridgeConfig::from_toml_str(&off).unwrap().codex.exec, None);
        assert_eq!(with_exec(&off), None, "enabled = false survives");
        let elsewhere = installed.replace("/data/local/echo/home\"", "/data/local/other/home\"");
        assert_ne!(elsewhere, installed);
        assert_eq!(with_exec(&elsewhere), None);
        assert_eq!(with_exec("not = [toml"), None);
        let inline = installed.replace("[codex]\n", "[codex]\nexec = { enabled = false }\n");
        assert_eq!(with_exec(&inline), None);
    }
}
