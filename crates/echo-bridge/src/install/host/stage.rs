//! Receive only the fixed auxiliary inputs of a verified C1 host stage.
use std::{io::Read, path::Path};

use echo_boot::Result;

use super::Files;
use crate::install::files::{self, ROOT};
use crate::install::payload::MANIFEST_LIMIT;

pub(in crate::install) fn receive(files: &Files<'_>, stage: &str, mut input: impl Read) -> Result<()> {
    let leaf = stage
        .strip_prefix("/data/local/echo-setup-")
        .and_then(|relative| relative.strip_suffix("/bundle"))
        .filter(|leaf| !leaf.is_empty() && leaf.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'))
        .ok_or("invalid release stage")?;
    let parent = files.path(&format!("/data/local/echo-setup-{leaf}"));
    let stage = files.path(stage);
    for directory in [&parent, &stage, &stage.join("bin")] {
        let metadata = files
            .protected(directory)?
            .metadata()
            .map_err(|_| "inspect release stage")?;
        if files::mode(&metadata) != 0o700 {
            return Err("unsafe release stage");
        }
    }
    files.trusted_file(&stage.join("bin/echo-bridge"))?;
    files.directory(&stage.join("examples"), ROOT, 0o700)?;
    for (name, limit, mode) in [
        ("MANIFEST", MANIFEST_LIMIT, 0o600),
        ("bin/codex-app-server", 384 * 1024 * 1024, 0o700),
        ("bin/cacert.pem", 1024 * 1024, 0o600),
        ("examples/bridge.echo.toml", 1024 * 1024, 0o600),
    ] {
        member(&mut input, files, &stage.join(name), limit, mode, false)?;
    }
    member(
        &mut input,
        files,
        &parent.join("magiskpolicy"),
        1024 * 1024,
        0o700,
        true,
    )?;
    member(&mut input, files, &stage.join(".host-config"), 1024 * 1024, 0o600, true)?;
    if input.read(&mut [0]).map_err(|_| "read staged release input")? != 0 {
        return Err("unexpected trailing release input");
    }
    Ok(())
}

fn member(input: &mut impl Read, files: &Files<'_>, path: &Path, limit: u64, mode: u32, optional: bool) -> Result<()> {
    let mut size = [0; 8];
    input.read_exact(&mut size).map_err(|_| "read staged release size")?;
    let size = u64::from_le_bytes(size);
    if size == 0 && optional {
        return Ok(());
    }
    if size == 0 || size > limit {
        return Err("invalid staged release size");
    }
    files.stage(input, size, path, mode)
}
