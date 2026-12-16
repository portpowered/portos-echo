//! A no-awk PATH for device-script witnesses. The Echo Show 5 (Android 7.1)
//! has no awk (docs/program/baselines.md). Only the named host tools are
//! linked in; the awk stub records the call and fails, so a script that still
//! reaches for awk fails its witness. sha256sum and `head -c` stay available
//! for the trace witness although Android 7.1's toybox lacks both.
use std::{
    ffi::OsString,
    fs, io,
    os::unix::fs::{PermissionsExt as _, symlink},
    path::Path,
};

/// The host tools linked in, by the toybox applet name.
const TOOLS: [&str; 21] = [
    "cat",
    "chmod",
    "df",
    "find",
    "head",
    "ls",
    "mkdir",
    "mv",
    "printf",
    "readlink",
    "rm",
    "sed",
    "sh",
    "sha256sum",
    "sort",
    "stat",
    "tail",
    "tee",
    "touch",
    "tr",
    "wc",
];

/// Prefix `root` (for fixture shims) to the restricted tool directory.
pub fn path(root: &Path) -> io::Result<OsString> {
    let bin = root.join("android-7.1-tools");
    if !bin.exists() {
        fs::create_dir(&bin)?;
        for tool in TOOLS {
            let host = ["/bin", "/usr/bin"]
                .iter()
                .map(|directory| Path::new(directory).join(tool))
                .find(|candidate| candidate.exists())
                .ok_or_else(|| io::Error::other(format!("host lacks {tool}")))?;
            symlink(host, bin.join(tool))?;
        }
        let awk = bin.join("awk");
        let log = root.join("awk-called");
        let log = log.to_str().ok_or_else(|| io::Error::other("fixture path"))?;
        fs::write(&awk, format!("#!/bin/sh\nprintf 'awk\\n' >> '{log}'\nexit 127\n"))?;
        fs::set_permissions(&awk, fs::Permissions::from_mode(0o700))?;
    }
    let mut path = root.as_os_str().to_owned();
    path.push(":");
    path.push(&bin);
    Ok(path)
}

/// Fails when any witness under `root` reached for awk.
pub fn assert_unused(root: &Path) {
    assert!(!root.join("awk-called").exists(), "a device script called awk");
}
