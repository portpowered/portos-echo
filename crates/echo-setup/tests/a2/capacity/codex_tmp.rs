//! Synthetic Codex startup entries shared by the capacity and transaction witnesses.
use std::{fs, io, os::unix::fs::symlink, path::Path};

pub const TMP: &str = "codex-home/tmp";
pub const ALIASES: &str = "codex-home/tmp/arg0/codex-arg0XXXX";
pub const AUTH: &[u8; 7] = b"fixture";
pub const PAIRING: &[u8; 64] = &[b'a'; 64];

pub fn seed_tmp(private: &Path, with_aliases: bool) -> io::Result<()> {
    let aliases = private.join(ALIASES);
    fs::create_dir_all(&aliases)?;
    fs::write(aliases.join("codex-app-server"), b"elevenbytes")?;
    if with_aliases {
        for link in ["apply_patch", "applypatch", "codex-execve-wrapper"] {
            symlink("codex-app-server", aliases.join(link))?;
        }
    }
    Ok(())
}
